//! `chisel ready [--json]`: can Chisel answer for this project now? One line, from the counts
//! file beside the snapshot (no tree scan, no lock, nothing created). Exits 0 whatever the
//! state; 1 only when the state cannot be told.

use crate::cli::Args;
use crate::json::{self, Value};
use crate::store;
use std::path::Path;

/// The state, as `{"tool","version","ready","state","summary","fix"}`.
pub fn report(args: &Args) -> Value {
    let fix = |tool: &str| -> Value {
        if crate::engine::under_harness() {
            Value::String(format!("{}{tool}", crate::engine::tool_prefix()))
        } else {
            Value::String(format!("chisel {tool}"))
        }
    };
    let answer = |ready: bool, state: &str, summary: String, fix: Value| {
        Value::object(vec![
            ("tool".into(), Value::String("chisel".into())),
            (
                "version".into(),
                Value::String(env!("CARGO_PKG_VERSION").into()),
            ),
            ("ready".into(), Value::Bool(ready)),
            ("state".into(), Value::String(state.into())),
            ("summary".into(), Value::String(summary)),
            ("fix".into(), fix),
        ])
    };
    if let Some(message) = &args.no_project {
        let short = message.split(". ").next().unwrap_or(message).to_string();
        return answer(
            false,
            "missing",
            short,
            Value::String("set CHISEL_PROJECT_DIR to the repository".into()),
        );
    }
    let dir = args
        .storage_dir
        .clone()
        .unwrap_or_else(|| args.project_dir.join(".chisel"));
    if !dir.join(store::STORE_NAME).is_file() {
        return answer(
            false,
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
                    false,
                    "damaged",
                    format!("the snapshot cannot be read: {}", e.0),
                    fix("analyze"),
                )
            }
        },
    };
    let n = |k: &str| counts.get(k).and_then(|v| v.as_i64()).unwrap_or(0);
    if let Some(job) = live_job(&counts) {
        return answer(
            false,
            "building",
            format!(
                "a {} job ({}) is running; read tools wait for it or answer with its job_id",
                job.1, job.0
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
                true,
                "ready",
                "analysed: no code file Chisel reads in this project".into(),
                Value::Null,
            );
        }
        return answer(false, "empty", format!("snapshot holds no analysis ({} recorded results); the first read tool call analyses the project", n("test_results")), fix("analyze"));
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
    match head(&args.project_dir) {
        Some(now) if !analysed_head.is_empty() && now != analysed_head => {
            // Behind HEAD, still answerable: read tools re-index a small diff on use.
            answer(
                true,
                "stale",
                format!(
                    "{facts}; analysed at {}, HEAD is {}",
                    short(&analysed_head),
                    short(&now)
                ),
                fix("update"),
            )
        }
        _ => answer(true, "ready", facts, Value::Null),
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

fn short(sha: &str) -> &str {
    sha.get(..10).unwrap_or(sha)
}

/// HEAD's commit, read from `.git` without running git (a loose ref or `packed-refs`).
fn head(project: &Path) -> Option<String> {
    let root = crate::engine::git_root(project)?;
    let dotgit = root.join(".git");
    let gitdir = if dotgit.is_dir() {
        dotgit
    } else {
        let text = std::fs::read_to_string(&dotgit).ok()?;
        root.join(text.lines().find_map(|l| l.strip_prefix("gitdir:"))?.trim())
    };
    let common = match std::fs::read_to_string(gitdir.join("commondir")) {
        Ok(rel) => gitdir.join(rel.trim()),
        Err(_) => gitdir.clone(),
    };
    let text = std::fs::read_to_string(gitdir.join("HEAD")).ok()?;
    let text = text.trim();
    let Some(name) = text.strip_prefix("ref:").map(str::trim) else {
        return Some(text.to_string());
    };
    for dir in [&gitdir, &common] {
        if let Ok(sha) = std::fs::read_to_string(dir.join(name)) {
            return Some(sha.trim().to_string());
        }
    }
    let packed = std::fs::read_to_string(common.join("packed-refs")).ok()?;
    packed.lines().find_map(|l| {
        l.strip_suffix(name)
            .map(|sha| sha.trim().to_string())
            .filter(|sha| sha.len() >= 40)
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
    0
}
