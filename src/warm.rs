//! Incremental `--warm` pre-warming, `Value` <-> `velum::json::JsonValue` bridging,
//! and compact-by-default (`<= 4 KB`, opt-in `verbose: true`) response shaping.

use crate::cli::Args;
use crate::engine::Engine;
use crate::json::Value;
use crate::velum::compact::{shape_json_object, CompactConfig};
use crate::velum::health::HealthState;
use crate::velum::json::JsonValue;
use std::time::{Duration, Instant};

/// Default compact JSON byte cap for standalone MCP responses (`<= 4 KB`).
pub const COMPACT_MAX_BYTES: usize = 3840;

/// Convert a Chisel `crate::json::Value` into a Velum `JsonValue`.
pub fn value_to_velum_json(v: &Value) -> JsonValue {
    match v {
        Value::Null => JsonValue::Null,
        Value::Bool(b) => JsonValue::Bool(*b),
        Value::Int(i) => JsonValue::Int(*i),
        Value::Float(f) => JsonValue::Float(*f),
        Value::String(s) => JsonValue::Str(s.clone()),
        Value::Shared(s) => JsonValue::Str(s.as_str().to_string()),
        Value::Array(items) => JsonValue::Array(items.iter().map(value_to_velum_json).collect()),
        Value::Object(pairs) => JsonValue::Object(
            pairs
                .iter()
                .map(|(k, val)| (k.as_str().to_string(), value_to_velum_json(val)))
                .collect(),
        ),
    }
}

/// Convert a Velum `JsonValue` back into a Chisel `crate::json::Value`.
pub fn velum_json_to_value(v: &JsonValue) -> Value {
    match v {
        JsonValue::Null => Value::Null,
        JsonValue::Bool(b) => Value::Bool(*b),
        JsonValue::Int(i) => Value::Int(*i),
        JsonValue::Float(f) => Value::Float(*f),
        JsonValue::Str(s) => Value::String(s.clone()),
        JsonValue::Array(items) => Value::Array(items.iter().map(velum_json_to_value).collect()),
        JsonValue::Object(pairs) => Value::Object(
            pairs
                .iter()
                .map(|(k, val)| {
                    (
                        crate::json::SharedStr::from(k.clone()),
                        velum_json_to_value(val),
                    )
                })
                .collect(),
        ),
    }
}

/// Shape an arbitrary `Value` into `<= max_bytes` UTF-8 bytes unless `verbose == true`.
///
/// Small payloads already under `max_bytes` pass through untouched so existing contracts
/// and structured responses keep every field intact.
pub fn compact_value(value: Value, verbose: bool, max_bytes: usize) -> Value {
    if verbose {
        return value;
    }
    let raw_len = crate::json::to_string(&value).map(|s| s.len()).unwrap_or(0);
    if raw_len <= max_bytes {
        return value;
    }
    let cfg = CompactConfig::compact(max_bytes)
        .with_hint("Pass verbose: true (--verbose) for full output.");
    let shaped = shape_json_object(value_to_velum_json(&value), &cfg);
    velum_json_to_value(&shaped.value)
}

/// Detect a non-git parent directory containing multiple nested repositories or
/// projects (e.g. `~/coding_projects`) so `chisel --warm` never triggers an
/// unbounded cross-repository walk and memory explosion.
fn multi_project_container_count(dir: &std::path::Path) -> Option<usize> {
    if crate::engine::git_root(dir).is_some() {
        return None;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return None;
    };
    let mut git_children = 0usize;
    let mut project_children = 0usize;
    for ent in rd.flatten().take(256) {
        let name = ent.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(ft) = ent.file_type() else {
            continue;
        };
        if !ft.is_dir() || ft.is_symlink() {
            continue;
        }
        let child = ent.path();
        if child.join(".git").exists() {
            git_children += 1;
            project_children += 1;
        } else if [
            "Cargo.toml",
            "package.json",
            "pyproject.toml",
            "go.mod",
            "pom.xml",
        ]
        .iter()
        .any(|m| child.join(m).is_file())
        {
            project_children += 1;
        }
    }
    if git_children >= 2 || project_children >= 3 {
        Some(project_children)
    } else {
        None
    }
}

struct WarmLockGuard(std::path::PathBuf);
impl Drop for WarmLockGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

const WARM_LOCK_STALE_SECS: u64 = 300;

fn try_acquire_warm_lock(storage_dir: &std::path::Path) -> Option<WarmLockGuard> {
    use std::io::Write;
    let _ = std::fs::create_dir_all(storage_dir);
    let lock = storage_dir.join("warm.lock");
    for attempt in 0..2 {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock)
        {
            Ok(mut f) => {
                let _ = writeln!(f, "pid={}", std::process::id());
                return Some(WarmLockGuard(lock));
            }
            Err(_) if attempt == 0 => {
                let stale = std::fs::metadata(&lock)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age.as_secs() >= WARM_LOCK_STALE_SECS);
                if stale {
                    let _ = std::fs::remove_file(&lock);
                    continue;
                }
                return None;
            }
            Err(_) => return None,
        }
    }
    None
}

/// Fast incremental `chisel warm` / `chisel --warm` runner.
///
/// - Refuses `$HOME`, filesystem roots, and multi-project container folders.
/// - Serializes concurrent `--warm` invocations via an atomic `warm.lock`.
/// - When a snapshot already exists, performs fast incremental `update` (mtime/size/git diff).
/// - When no snapshot exists, runs initial `analyze` (bounded by `--wait-ms` when set, returning
///   a structured non-error `{"status":"indexing","health":"INDEXING",...}` envelope if exceeded).
pub fn run_warm(args: &Args) -> Result<i32, String> {
    if let Some(msg) = &args.no_project {
        let body = Value::object(vec![
            ("status".into(), Value::String("error".into())),
            (
                "health".into(),
                Value::String(HealthState::Error.as_str().into()),
            ),
            ("message".into(), Value::String(msg.clone())),
        ]);
        if args.json {
            println!(
                "{}",
                crate::json::to_string_pretty(&body).unwrap_or_default()
            );
        } else {
            eprintln!("Error: {msg}");
        }
        return Ok(1);
    }

    if let Some(child_count) = multi_project_container_count(&args.project_dir) {
        let msg = format!(
            "project_root looks like a multi-project container ({child_count} child projects). Target a single child repository with --project-root <repo> instead."
        );
        let body = Value::object(vec![
            ("status".into(), Value::String("error".into())),
            (
                "health".into(),
                Value::String(HealthState::Error.as_str().into()),
            ),
            ("message".into(), Value::String(msg.clone())),
        ]);
        if args.json {
            println!(
                "{}",
                crate::json::to_string_pretty(&body).unwrap_or_default()
            );
        } else {
            eprintln!("Error: {msg}");
        }
        return Ok(1);
    }

    let started = Instant::now();
    let mut engine = Engine::open(&args.project_dir, args.storage_dir.as_deref())?;
    let Some(_warm_lock) = try_acquire_warm_lock(engine.store.dir()) else {
        let elapsed_ms = started.elapsed().as_millis() as i64;
        let reply = Value::object(vec![
            ("status".into(), Value::String("indexing".into())),
            (
                "health".into(),
                Value::String(HealthState::Indexing.as_str().into()),
            ),
            ("tool".into(), Value::String("chisel".into())),
            ("operation".into(), Value::String("warm".into())),
            (
                "progress".into(),
                Value::String("another chisel warm is already in progress".into()),
            ),
            ("elapsed_ms".into(), Value::Int(elapsed_ms)),
        ]);
        if args.json {
            println!(
                "{}",
                crate::json::to_string_pretty(&reply).unwrap_or_default()
            );
        } else {
            println!("chisel warm (busy): INDEXING in {elapsed_ms} ms");
        }
        return Ok(0);
    };
    if args.allow_repo_extractor {
        engine.allow_repo_extractor = true;
    }
    engine.default_worktree = args.default_worktree.clone();
    let already_analyzed = engine.analyzed();
    let op = if already_analyzed && !args.force {
        "update"
    } else {
        "analyze"
    };

    let outcome = if let Some(ms) = args.wait_ms {
        let clamped_ms = ms.min(7 * 86_400 * 1000);
        engine.inline_jobs = false;
        engine.call_budget = Some(Duration::from_millis(clamped_ms));
        let mut call_args = vec![(
            "waitSeconds".into(),
            Value::Float((clamped_ms as f64) / 1000.0),
        )];
        if args.force {
            call_args.push(("force".into(), Value::Bool(true)));
        }
        engine.dispatch(op, &Value::object(call_args))?
    } else {
        engine.inline_jobs = true;
        if op == "update" {
            engine.update()?
        } else {
            engine.analyze()?
        }
    };

    let elapsed_ms = started.elapsed().as_millis() as i64;
    let status = outcome
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("ready");

    let reply = if matches!(status, "queued" | "running" | "indexing") {
        let job_id = outcome
            .get("job_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let pct = outcome
            .get("progress_pct")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        Value::object(vec![
            ("status".into(), Value::String("indexing".into())),
            (
                "health".into(),
                Value::String(HealthState::Indexing.as_str().into()),
            ),
            ("tool".into(), Value::String("chisel".into())),
            ("operation".into(), Value::String(op.into())),
            ("job_id".into(), Value::String(job_id)),
            (
                "progress".into(),
                Value::String(format!("{pct}% ({elapsed_ms} ms)")),
            ),
            ("progress_pct".into(), Value::Int(pct)),
            ("elapsed_ms".into(), Value::Int(elapsed_ms)),
        ])
    } else if matches!(status, "error" | "git_error" | "failed") {
        let mut err = outcome;
        err.insert("health", Value::String(HealthState::Error.as_str().into()));
        err.insert("elapsed_ms", Value::Int(elapsed_ms));
        err
    } else {
        let _ = engine.store.reload();
        let code_units = engine.store.array_len("code_units") as i64;
        let health = if code_units > 0 {
            HealthState::Ready
        } else {
            HealthState::ReadyEmpty
        };
        let mut pairs = vec![
            ("status".into(), Value::String("ready".into())),
            ("health".into(), Value::String(health.as_str().into())),
            ("tool".into(), Value::String("chisel".into())),
            ("operation".into(), Value::String(op.into())),
            ("incremental".into(), Value::Bool(op == "update")),
            ("elapsed_ms".into(), Value::Int(elapsed_ms)),
            ("code_units".into(), Value::Int(code_units)),
        ];
        for key in [
            "code_files_scanned",
            "files_updated",
            "new_commits",
            "test_units_found",
            "test_edges_built",
        ] {
            if let Some(v) = outcome.get(key) {
                pairs.push((key.into(), v.clone()));
            }
        }
        Value::object(pairs)
    };

    if args.json {
        println!(
            "{}",
            crate::json::to_string_pretty(&reply).unwrap_or_default()
        );
    } else {
        let health = reply.get("health").and_then(|v| v.as_str()).unwrap_or("");
        println!("chisel warm ({op}): {health} in {elapsed_ms} ms");
    }
    let failed = reply.get("status").and_then(|v| v.as_str()) == Some("error");
    Ok(if failed { 1 } else { 0 })
}
