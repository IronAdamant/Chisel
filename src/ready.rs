//! `chisel ready [--json]`: can Chisel answer for this project now? One line, from the counts
//! file beside the snapshot and `.git/HEAD` (no tree scan, no lock, nothing created; one
//! `git rev-list --count` when HEAD has moved). A map behind HEAD is `ready`: the next read call
//! brings it up to date itself. Emits unambiguous 5-state `health` (`UNINDEXED | INDEXING |
//! READY_EMPTY | READY | ERROR`) alongside legacy `state`. Exits 0 whatever the state; 1 only
//! when it cannot be told.

use crate::cli::Args;
use crate::json::{self, Value};
use crate::store;
use crate::velum::health::HealthState;

/// The state, as `{"tool","version","ready","health","state","summary","fix"}`.
pub fn report(args: &Args) -> Value {
    let fix = |tool: &str| -> Value {
        if crate::engine::under_harness() {
            Value::String(format!("{}{tool}", crate::engine::tool_prefix()))
        } else {
            Value::String(format!("chisel {tool}"))
        }
    };
    let answer = |health: HealthState, state: &str, summary: String, fix: Value| {
        Value::object(vec![
            ("tool".into(), Value::String("chisel".into())),
            (
                "version".into(),
                Value::String(env!("CARGO_PKG_VERSION").into()),
            ),
            ("ready".into(), Value::Bool(health.is_ready())),
            ("health".into(), Value::String(health.as_str().into())),
            ("state".into(), Value::String(state.into())),
            ("summary".into(), Value::String(summary)),
            ("fix".into(), fix),
        ])
    };
    if let Some(message) = &args.no_project {
        let short = message.split(". ").next().unwrap_or(message).to_string();
        let health = if short.contains("refusing home")
            || short.contains("refusing filesystem root")
            || short.contains("unsafe path rejected")
            || short.contains("invalid path")
        {
            HealthState::Error
        } else {
            HealthState::Unindexed
        };
        return answer(
            health,
            "missing",
            short,
            Value::String("set CHISEL_PROJECT_DIR to the repository".into()),
        );
    }
    let dir = args
        .storage_dir
        .clone()
        .unwrap_or_else(|| args.project_dir.join(".chisel"));
    if let Err(msg) = crate::allowlist_sig::reject_reparse_storage_dir(&dir) {
        return answer(HealthState::Error, "damaged", msg, fix("analyze"));
    }
    if !dir.join(store::STORE_NAME).is_file() {
        return answer(
            HealthState::Unindexed,
            "missing",
            "no snapshot yet; the first read tool call analyses the project, or run analyze".into(),
            fix("analyze"),
        );
    }
    let counts = match store::read_counts(&dir) {
        Some(counts) => counts,
        // Written by an older Chisel, or torn: read the snapshot itself, once.
        None => match store::peek_snapshot(&dir) {
            Ok(doc) => store::counts_of(&doc),
            Err(e) => {
                return answer(
                    HealthState::Error,
                    "damaged",
                    format!("the snapshot cannot be read: {}", e.0),
                    fix("analyze"),
                )
            }
        },
    };
    let n = |k: &str| counts.get(k).and_then(|v| v.as_i64()).unwrap_or(0);
    let job = live_job(&counts);
    // An analyze job builds the map: nothing to answer from yet. An update job (a read call's
    // catch-up after a commit) leaves the old map answerable, and its answers say how old it is.
    if let Some((id, kind)) = job
        .as_ref()
        .filter(|j| j.1 != "update" || n("code_units") == 0)
    {
        return answer(
            HealthState::Indexing,
            "building",
            format!(
                "a {kind} job ({id}) is running; read tools wait for it or answer with its job_id"
            ),
            Value::Null,
        );
    }
    let analysed = counts
        .get("analyzer_version")
        .and_then(|v| v.as_str())
        .is_some();
    if n("code_units") == 0 {
        if analysed {
            return answer(
                HealthState::ReadyEmpty,
                "ready",
                "analysed: no code file Chisel reads in this project".into(),
                Value::Null,
            );
        }
        return answer(
            HealthState::Unindexed,
            "empty",
            format!(
                "snapshot holds no analysis ({} recorded results); the first read tool call analyses the project",
                n("test_results")
            ),
            fix("analyze"),
        );
    }
    let facts = format!(
        "{} code files, {} code units, {} test units, {} test edges, {} commits",
        n("code_files"),
        n("code_units"),
        n("test_units"),
        n("test_edges"),
        n("commits")
    );
    let analysed_head = counts
        .get("analyzed_head")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let analysed_at = counts
        .get("analyzed_at")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .or_else(|| crate::engine::file_mtime_iso_utc(&dir.join(store::STORE_NAME)));
    let head_now = crate::engine::read_head(&args.project_dir);
    let behind = match (&head_now, analysed_head.as_str()) {
        (Some(now), ah) if !ah.is_empty() && now == ah => Some(0u64),
        (Some(now), ah) if !ah.is_empty() => {
            let ga = crate::git::GitAnalyzer::new(args.project_dir.to_string_lossy());
            match ga.count_between(ah, now) {
                Some(0) => ga.count_between(now, ah).filter(|&n| n > 0),
                other => other,
            }
        }
        _ => None,
    };
    let with_freshness = |mut v: Value| {
        if let Some(n) = behind {
            v.insert("behind_commits", Value::Int(n as i64));
        }
        if let Some(ts) = &analysed_at {
            v.insert("analysed_at", Value::String(ts.clone()));
        }
        v
    };
    if let Some((id, _)) = job {
        return with_freshness(answer(
            HealthState::Ready,
            "ready",
            format!("{facts}; update job {id} is bringing it up to HEAD, answers until then say how far behind they are"),
            Value::Null,
        ));
    }
    match head_now {
        Some(now) if !analysed_head.is_empty() && now != analysed_head => {
            // Behind HEAD, and that is no fault: the next read call refreshes it first.
            with_freshness(answer(
                HealthState::Ready,
                "ready",
                format!(
                    "{facts}; {}, the next read call brings it up to date",
                    crate::engine::age_text(&analysed_head, &now, behind)
                ),
                Value::Null,
            ))
        }
        _ => with_freshness(answer(HealthState::Ready, "ready", facts, Value::Null)),
    }
}

/// A job row the snapshot says is running, younger than the job time limit (a server that died
/// mid-job leaves its row behind).
fn live_job(counts: &Value) -> Option<(String, String)> {
    let now = crate::engine::now_secs();
    let limit = crate::engine::job_time_limit().as_secs_f64();
    counts
        .get("jobs_running")?
        .as_array()?
        .iter()
        .find_map(|j| {
            let started = j.get("started_at").and_then(|v| v.as_f64())?;
            (now - started < limit).then(|| {
                (
                    j.get("job_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    j.get("kind")
                        .and_then(|v| v.as_str())
                        .unwrap_or("analyze")
                        .to_string(),
                )
            })
        })
}

/// The command: one line of JSON with `--json`, else the summary and the fix.
pub fn run(args: &Args) -> i32 {
    let value = report(args);
    if args.json {
        println!("{}", json::to_string(&value).unwrap_or_default());
    } else {
        let state = value.get("state").and_then(|v| v.as_str()).unwrap_or("");
        let summary = value.get("summary").and_then(|v| v.as_str()).unwrap_or("");
        println!("chisel {state}: {summary}");
        if let Some(fix) = value.get("fix").and_then(|v| v.as_str()) {
            println!("fix: {fix}");
        }
    }
    if value.get("health").and_then(|v| v.as_str()) == Some("ERROR") {
        1
    } else {
        0
    }
}
