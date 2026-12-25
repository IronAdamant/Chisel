//! Scale, job, shard, and contract checks against the shipped engine and binary.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Serializes process-global `CHISEL_JOB_PACE_MS` env mutations across concurrent
/// `--test-threads=4` runs in `tests/scale.rs` and always cleans up on drop.
struct JobPaceGuard {
    _lock: MutexGuard<'static, ()>,
}

impl JobPaceGuard {
    fn set(ms: &str) -> Self {
        static LOCK: Mutex<()> = Mutex::new(());
        let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("CHISEL_JOB_PACE_MS", ms);
        Self { _lock: guard }
    }
}

impl Drop for JobPaceGuard {
    fn drop(&mut self) {
        std::env::remove_var("CHISEL_JOB_PACE_MS");
    }
}

fn scratch(name: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let p = std::env::temp_dir().join(format!("chisel-scale-{name}-{t}-{n}"));
    fs::create_dir_all(&p).unwrap();
    p
}

/// The snapshot as JSON text with every table expanded (some are compact on disk).
fn plain_snapshot(file: &Path) -> String {
    let snap = chisel::store::Store::open(file.parent().unwrap()).unwrap();
    chisel::json::to_string(&snap.doc).unwrap()
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn init_repo(dir: &Path) {
    git(dir, &["init", "-b", "main"]);
    git(dir, &["config", "user.email", "a@example.com"]);
    git(dir, &["config", "user.name", "Solo"]);
    git(dir, &["config", "commit.gpgsign", "false"]);
    git(dir, &["config", "core.autocrlf", "false"]);
}

fn commit_all(dir: &Path, msg: &str) {
    git(dir, &["add", "-A"]);
    let status = Command::new("git")
        .args(["commit", "-m", msg])
        .env("GIT_AUTHOR_DATE", "2024-03-01T00:00:00+00:00")
        .env("GIT_COMMITTER_DATE", "2024-03-01T00:00:00+00:00")
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "{msg}");
}

fn overlap_runner(
    log: Arc<Mutex<Vec<String>>>,
    inflight: Arc<AtomicUsize>,
    max_seen: Arc<AtomicUsize>,
) -> chisel::git::GitRunner {
    Arc::new(move |repo, args| {
        log.lock().unwrap().push(args.join(" "));
        let tracked = args
            .iter()
            .any(|arg| *arg == "blame" || arg.starts_with("-L:"));
        if tracked {
            let now = inflight.fetch_add(1, Ordering::SeqCst) + 1;
            max_seen.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(40));
        }
        let mut cmd = Command::new("git");
        cmd.args(args).current_dir(repo);
        let out = cmd.output();
        if tracked {
            inflight.fetch_sub(1, Ordering::SeqCst);
        }
        out
    })
}

fn churn_signature(snap: &str) -> Vec<String> {
    let doc = chisel::json::parse(snap).unwrap();
    doc.get("churn")
        .and_then(|v| v.as_array())
        .unwrap()
        .iter()
        .map(|row| {
            format!(
                "{}|{}|{}",
                row.get("file_path").and_then(|v| v.as_str()).unwrap_or(""),
                row.get("unit_name").and_then(|v| v.as_str()).unwrap_or(""),
                row.get("churn_score")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0)
            )
        })
        .collect()
}

fn recording_runner(log: Arc<Mutex<Vec<String>>>) -> chisel::git::GitRunner {
    Arc::new(move |repo, args| {
        log.lock().unwrap().push(args.join(" "));
        let mut cmd = std::process::Command::new("git");
        cmd.args(args).current_dir(repo);
        cmd.output()
    })
}

#[test]
fn noop_update_skips_blame_and_function_log() {
    let dir = scratch("noop");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/a.py"), "def a():\n    return 1\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    let log = Arc::new(Mutex::new(Vec::new()));
    engine.set_git_runner(recording_runner(Arc::clone(&log)));
    engine.analyze().unwrap();
    log.lock().unwrap().clear();
    let update = engine.update().unwrap();
    let text = chisel::json::to_string(&update).unwrap();
    assert!(
        text.contains("\"edge_rebuild_skipped\":true")
            || text.contains("\"edge_rebuild_skipped\": true"),
        "{text}"
    );
    let spawns = log.lock().unwrap().clone();
    assert!(
        spawns
            .iter()
            .all(|s| !s.contains("-L:") && !s.contains("blame")),
        "{spawns:?}"
    );
}

#[test]
fn one_changed_file_blames_only_that_file() {
    let dir = scratch("one");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/a.py"), "def a():\n    return 1\n").unwrap();
    fs::write(dir.join("src/b.py"), "def b():\n    return 2\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    fs::write(dir.join("src/a.py"), "def a():\n    return 3\n").unwrap();
    let log = Arc::new(Mutex::new(Vec::new()));
    engine.set_git_runner(recording_runner(Arc::clone(&log)));
    engine.source_reads = 0;
    let update = engine.update().unwrap();
    let text = chisel::json::to_string(&update).unwrap();
    assert!(
        text.contains("\"edge_rebuild_skipped\":true")
            || text.contains("\"edge_rebuild_skipped\": true"),
        "{text}"
    );
    assert_eq!(engine.source_reads, 0, "source-only update reread tests");
    let spawns = log.lock().unwrap().clone();
    let blames: Vec<_> = spawns
        .iter()
        .filter(|s| s.contains("blame"))
        .cloned()
        .collect();
    assert!(blames.iter().any(|s| s.contains("src/a.py")), "{blames:?}");
    assert!(blames.iter().all(|s| !s.contains("src/b.py")), "{blames:?}");
}

#[test]
fn unit_churn_skipped_above_2000_files() {
    let dir = scratch("cap");
    fs::create_dir_all(dir.join("src")).unwrap();
    for i in 0..2001 {
        fs::write(dir.join(format!("src/f{i}.py")), "def f():\n    return 1\n").unwrap();
    }
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    let log = Arc::new(Mutex::new(Vec::new()));
    engine.set_git_runner(recording_runner(Arc::clone(&log)));
    let summary = engine.analyze().unwrap();
    let text = chisel::json::to_string(&summary).unwrap();
    assert!(
        text.contains("\"unit_churn_skipped\":true")
            || text.contains("\"unit_churn_skipped\": true"),
        "{text}"
    );
    let spawns = log.lock().unwrap().clone();
    assert!(
        spawns.iter().all(|s| !s.contains("-L:")),
        "function log ran: {spawns:?}"
    );
    // With no function churn to compute, blame-only work keeps per-file `git blame` (as before
    // the history stream existed), so a deep history is never read in full for it.
    assert!(
        spawns.iter().all(|s| !s.contains("log -p")),
        "history stream ran above 2000 files"
    );
    assert_eq!(
        spawns.iter().filter(|s| s.starts_with("blame")).count(),
        2001
    );
    let snap = plain_snapshot(&store.join("store"));
    assert!(
        snap.contains("\"file_path\":\"src/f0.py\"") && snap.contains("\"unit_name\":\"\""),
        "file-level churn row missing: {snap}"
    );
}

fn diff_test_ids(engine: &mut chisel::Engine) -> Vec<String> {
    let diff = engine.diff_impact().unwrap();
    diff.as_array()
        .unwrap_or_else(|| panic!("{}", chisel::json::to_string(&diff).unwrap()))
        .iter()
        .filter_map(|row| {
            row.get("test_id")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
        .collect()
}

#[test]
fn diff_impact_on_an_untested_helper_names_the_tests_of_its_file() {
    let dir = scratch("helper");
    fs::create_dir_all(dir.join("tests")).unwrap();
    let calc = "def add(a, b):\n    return _norm(a) + _norm(b)\n\n\ndef scale(x):\n    return _norm(x) * 2\n\n\ndef _norm(x):\n    return x\n";
    fs::write(dir.join("calc.py"), calc).unwrap();
    fs::write(
        dir.join("tests/test_add.py"),
        "from calc import add\n\n\ndef test_add():\n    assert add(1, 2) == 3\n",
    )
    .unwrap();
    fs::write(
        dir.join("tests/test_scale.py"),
        "from calc import scale\n\n\ndef test_scale():\n    assert scale(2) == 4\n",
    )
    .unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    let both = vec![
        "tests/test_add.py:test_add".to_string(),
        "tests/test_scale.py:test_scale".to_string(),
    ];

    // Body edit: the hunk names `_norm`, which no test calls directly. Its file's tests still run it.
    fs::write(
        dir.join("calc.py"),
        calc.replace("    return x\n", "    return int(x)\n"),
    )
    .unwrap();
    let mut ids = diff_test_ids(&mut engine);
    ids.sort();
    assert_eq!(ids, both);

    // Signature edit: git's hunk header names the function *before* the hunk (`add`).
    // The changed line itself defines `scale`, so its test must be reported too.
    fs::write(
        dir.join("calc.py"),
        calc.replace("def scale(x):", "def scale(x, k=2):"),
    )
    .unwrap();
    let ids = diff_test_ids(&mut engine);
    assert!(
        ids.contains(&"tests/test_scale.py:test_scale".to_string()),
        "{ids:?}"
    );
}

#[test]
fn diff_impact_reads_all_changed_functions_from_one_diff_beside_the_file_list() {
    let dir = scratch("diffpool");
    fs::create_dir_all(dir.join("tests")).unwrap();
    for i in 0..4 {
        fs::write(
            dir.join(format!("m{i}.py")),
            format!("def f{i}():\n    return {i}\n"),
        )
        .unwrap();
        fs::write(
            dir.join(format!("tests/test_m{i}.py")),
            format!("from m{i} import f{i}\n\n\ndef test_f{i}():\n    assert f{i}() == {i}\n"),
        )
        .unwrap();
    }
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    for i in 0..4 {
        fs::write(
            dir.join(format!("m{i}.py")),
            format!("def f{i}():\n    return {i} + 0\n"),
        )
        .unwrap();
    }
    let inflight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let log = Arc::new(Mutex::new(Vec::new()));
    let (now, max, seen) = (Arc::clone(&inflight), Arc::clone(&peak), Arc::clone(&log));
    engine.set_git_runner(Arc::new(move |repo, args| {
        seen.lock().unwrap().push(args.join(" "));
        let tracked = ["-U0", "--name-only", "--abbrev-ref", "--others"]
            .iter()
            .any(|flag| args.contains(flag));
        if tracked {
            max.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(40));
        }
        let out = Command::new("git").args(args).current_dir(repo).output();
        if tracked {
            now.fetch_sub(1, Ordering::SeqCst);
        }
        out
    }));
    let mut ids = diff_test_ids(&mut engine);
    ids.sort();
    let expected: Vec<String> = (0..4)
        .map(|i| format!("tests/test_m{i}.py:test_f{i}"))
        .collect();
    assert_eq!(ids, expected);
    let diffs = log
        .lock()
        .unwrap()
        .iter()
        .filter(|a| a.contains("-U0"))
        .count();
    assert_eq!(diffs, 1, "one diff for all changed files");
    // On main the branch lookup, untracked listing, file list and diff all run in one round.
    assert!(
        peak.load(Ordering::SeqCst) >= 3,
        "diff_impact ran its git calls in more than one round"
    );
}

#[test]
fn typescript_test_file_produces_an_edge() {
    let dir = scratch("ts");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("src/calc.ts"),
        "export function add(a, b) {\n  return a + b;\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/calc.test.ts"),
        "import { add } from './calc';\ntest('add', () => add(1, 1));\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/calc.spec.ts"),
        "import { add } from './calc';\nit('add', () => add(1, 2));\n",
    )
    .unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    let snap = plain_snapshot(&store.join("store"));
    assert!(snap.contains("calc.test.ts"), "{snap}");
    assert!(snap.contains("calc.spec.ts"), "{snap}");
    assert!(
        snap.contains("src/calc.ts:add:function"),
        "no edge target for add: {snap}"
    );
}

#[test]
fn batch_record_flushes_once_and_jest_parses() {
    let jest = r#"{"testResults":[{"name":"src/calc.test.ts","assertionResults":[{"title":"add","status":"passed"},{"title":"sub","status":"failed"}]}]}"#;
    let rows = chisel::cli::parse_jest_json(jest);
    assert_eq!(rows.len(), 2);
    assert!(rows[0].1);
    assert!(!rows[1].1);
    let dir = scratch("batch");
    fs::write(dir.join("a.py"), "def a():\n    return 1\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    let before = engine
        .store
        .doc
        .get("generation")
        .and_then(|v| v.as_i64())
        .unwrap();
    let summary = engine.record_results_batch(&rows).unwrap();
    let text = chisel::json::to_string(&summary).unwrap();
    assert!(
        text.contains("\"generation_delta\":1") || text.contains("\"generation_delta\": 1"),
        "{text}"
    );
    let after = engine
        .store
        .doc
        .get("generation")
        .and_then(|v| v.as_i64())
        .unwrap();
    assert_eq!(after, before + 1);
}

#[cfg(unix)]
#[test]
fn cli_run_records_jest_stdout() {
    let dir = scratch("jestcli");
    fs::write(dir.join("a.py"), "def a():\n    return 1\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let jest = dir.join("jest");
    fs::write(&jest, "#!/bin/sh\nprintf '%s' '{\"testResults\":[{\"name\":\"a.test.ts\",\"assertionResults\":[{\"title\":\"ok\",\"status\":\"passed\"}]}]}'\n").unwrap();
    let _ = Command::new("chmod").arg("+x").arg(&jest).status();
    let bin = env!("CARGO_BIN_EXE_chisel");
    let _ = Command::new(bin)
        .args(["--json", "analyze", "--project-dir"])
        .arg(&dir)
        .arg("--storage-dir")
        .arg(&store)
        .status();
    let out = Command::new(bin)
        .args(["run", "--project-dir"])
        .arg(&dir)
        .arg("--storage-dir")
        .arg(&store)
        .arg("--")
        .arg(&jest)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let snap = plain_snapshot(&store.join("store"));
    assert!(snap.contains("a.test.ts:ok"), "{snap}");
}

#[test]
fn missing_required_arg_is_an_error() {
    let dir = scratch("args");
    fs::write(dir.join("a.py"), "def a():\n    return 1\n").unwrap();
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    let empty = chisel::json::Value::object(vec![]);
    let suggest = engine.dispatch("suggest_tests", &empty).unwrap();
    let text = chisel::json::to_string(&suggest).unwrap();
    assert!(
        text.contains("\"status\":\"error\"") || text.contains("\"status\": \"error\""),
        "{text}"
    );
    assert!(!text.starts_with('['), "{text}");
    let impact = engine.dispatch("impact", &empty).unwrap();
    let text = chisel::json::to_string(&impact).unwrap();
    assert!(text.contains("impact requires files"), "{text}");
}

#[test]
fn cli_record_result_without_passed_exits_nonzero() {
    let dir = scratch("record-cli");
    fs::write(dir.join("a.py"), "def a():\n    return 1\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let bin = env!("CARGO_BIN_EXE_chisel");
    let analyzed = Command::new(bin)
        .args(["--json", "analyze", "--project-dir"])
        .arg(&dir)
        .arg("--storage-dir")
        .arg(&store)
        .output()
        .unwrap();
    assert!(
        analyzed.status.success(),
        "{}",
        String::from_utf8_lossy(&analyzed.stderr)
    );
    let before = fs::read(store.join("store")).unwrap();
    let missing = Command::new(bin)
        .args(["--json", "record-result", "t", "--project-dir"])
        .arg(&dir)
        .arg("--storage-dir")
        .arg(&store)
        .output()
        .unwrap();
    assert_ne!(
        missing.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&missing.stderr)
    );
    let text = String::from_utf8_lossy(&missing.stdout);
    assert!(text.contains("record_result requires passed"), "{text}");
    assert!(
        !text.contains("\"passed\":true") && !text.contains("\"passed\": true"),
        "{text}"
    );
    let after = fs::read(store.join("store")).unwrap();
    assert_eq!(
        before, after,
        "record-result without --passed or --failed wrote the store"
    );
    let plain = Command::new(bin)
        .args(["record-result", "plain", "--project-dir"])
        .arg(&dir)
        .arg("--storage-dir")
        .arg(&store)
        .output()
        .unwrap();
    assert_ne!(
        plain.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&plain.stderr)
    );
    let plain_text = format!(
        "{}{}",
        String::from_utf8_lossy(&plain.stdout),
        String::from_utf8_lossy(&plain.stderr)
    );
    assert!(
        plain_text.contains("record_result requires passed"),
        "{plain_text}"
    );
    assert_eq!(
        fs::read(store.join("store")).unwrap(),
        before,
        "plain record-result wrote the store"
    );
    let failed = Command::new(bin)
        .args(["--json", "record-result", "t", "--failed", "--project-dir"])
        .arg(&dir)
        .arg("--storage-dir")
        .arg(&store)
        .output()
        .unwrap();
    assert_eq!(
        failed.status.code(),
        Some(0),
        "{} {}",
        String::from_utf8_lossy(&failed.stderr),
        String::from_utf8_lossy(&failed.stdout)
    );
    let snap = plain_snapshot(&store.join("store"));
    assert!(
        snap.contains("\"passed\":false") || snap.contains("\"passed\": false"),
        "{snap}"
    );
    let passed = Command::new(bin)
        .args(["--json", "record-result", "ok", "--passed", "--project-dir"])
        .arg(&dir)
        .arg("--storage-dir")
        .arg(&store)
        .output()
        .unwrap();
    assert_eq!(
        passed.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&passed.stderr)
    );
    let snap = plain_snapshot(&store.join("store"));
    assert!(
        snap.contains("\"test_id\":\"ok\"") || snap.contains("\"test_id\": \"ok\""),
        "{snap}"
    );
    assert!(
        snap.contains("\"passed\":true") || snap.contains("\"passed\": true"),
        "{snap}"
    );
}

/// 0.24.0: over the inline limit (50, or `auto_update_limit`) the refresh starts an update
/// job and names it, so the next step is one call; at or under the limit it runs inline.
#[test]
fn auto_update_above_the_limit_starts_an_update_job_and_names_it() {
    use chisel::json::Value;
    let dir = scratch("auto");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("src/a.py"),
        "def a():
    return 1
",
    )
    .unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    for i in 0..51 {
        fs::write(
            dir.join(format!("src/n{i}.py")),
            "def n():
    return 1
",
        )
        .unwrap();
    }
    let args = |limit: Option<i64>| {
        let mut pairs = vec![
            ("auto_update".into(), Value::Bool(true)),
            ("file_path".into(), Value::String("src/a.py".into())),
        ];
        if let Some(n) = limit {
            pairs.push(("auto_update_limit".into(), Value::Int(n)));
        }
        Value::object(pairs)
    };
    let result = engine.dispatch("suggest_tests", &args(None)).unwrap();
    let text = chisel::json::to_string(&result).unwrap();
    assert_eq!(
        result
            .get("auto_update_skip_reason")
            .and_then(|v| v.as_str()),
        Some("too_many_changed_files"),
        "{text}"
    );
    let job = result
        .get("auto_update_job_id")
        .and_then(|v| v.as_str())
        .unwrap_or_else(|| panic!("no job id: {text}"))
        .to_string();
    assert!(
        text.contains("51 files changed (auto_update_limit 50)")
            && text.contains(&format!("job_status with job_id {job}")),
        "{text}"
    );
    let steps = chisel::next_steps::compute_next_steps("suggest_tests", &result);
    assert_eq!(
        steps[0].get("tool").and_then(|v| v.as_str()),
        Some("job_status"),
        "the next step is the job, not a synchronous update: {steps:?}"
    );
    let mut status = String::new();
    for _ in 0..600 {
        let st = engine
            .dispatch(
                "job_status",
                &Value::object(vec![("job_id".into(), Value::String(job.clone()))]),
            )
            .unwrap();
        status = st
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if status == "completed" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(status, "completed");
    let after = engine.dispatch("suggest_tests", &args(None)).unwrap();
    assert!(
        after.get("auto_update_skip_reason").is_none(),
        "the job refreshed the snapshot: {}",
        chisel::json::to_string(&after).unwrap()
    );
    // A higher limit refreshes inline.
    for i in 0..60 {
        fs::write(
            dir.join(format!("src/m{i}.py")),
            "def m():
    return 1
",
        )
        .unwrap();
    }
    let inline = engine.dispatch("suggest_tests", &args(Some(100))).unwrap();
    assert!(
        inline.get("auto_update_skip_reason").is_none()
            && inline.get("auto_update_job_id").is_none(),
        "{}",
        chisel::json::to_string(&inline).unwrap()
    );
    let stats = engine.dispatch("stats", &Value::object(vec![])).unwrap();
    assert_eq!(
        stats.get("file_hashes").and_then(|v| v.as_i64()),
        Some(112),
        "every new file is in the snapshot"
    );
}

#[test]
fn force_analyze_above_300_is_auto_queued_and_cancel_stops_it() {
    let dir = scratch("jobs");
    fs::create_dir_all(dir.join("src")).unwrap();
    for i in 0..301 {
        fs::write(dir.join(format!("src/f{i}.py")), "def f():\n    return 1\n").unwrap();
    }
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let _pace = JobPaceGuard::set("400");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    let args = chisel::json::Value::object(vec![("force".into(), chisel::json::Value::Bool(true))]);
    let started = std::time::Instant::now();
    let result = engine.dispatch("analyze", &args).unwrap();
    assert!(
        started.elapsed().as_secs() < 15,
        "auto_queued waited on the scan"
    );
    let text = chisel::json::to_string(&result).unwrap();
    assert!(text.contains("auto_queued"), "{text}");
    let id = result
        .get("job_id")
        .and_then(|v| v.as_str())
        .unwrap()
        .to_string();
    assert!(id.starts_with("job-") && id != "job-1", "{id}");
    let cancel_args = chisel::json::Value::object(vec![(
        "job_id".into(),
        chisel::json::Value::String(id.clone()),
    )]);
    engine.dispatch("cancel_job", &cancel_args).unwrap();
    let mut saw_cancel = false;
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
        let status = engine.job_status_value(&id);
        let text = chisel::json::to_string(&status).unwrap();
        if text.contains("cancelled") {
            saw_cancel = true;
            break;
        }
    }
    drop(_pace);
    assert!(saw_cancel, "cancel was not observed");
}

#[test]
fn two_shards_aggregate_and_unknown_shard_errors() {
    let dir = scratch("shards");
    fs::create_dir_all(dir.join("frontend")).unwrap();
    fs::create_dir_all(dir.join("backend")).unwrap();
    fs::write(dir.join("frontend/a.py"), "def a():\n    return 1\n").unwrap();
    fs::write(dir.join("backend/b.py"), "def b():\n    return 2\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.set_shards(vec![
        ("frontend".into(), "frontend".into()),
        ("backend".into(), "backend".into()),
    ]);
    engine.analyze().unwrap();
    assert!(store.join("shards/frontend/store").exists());
    assert!(store.join("shards/backend/store").exists());
    let stats = engine.stats().unwrap();
    let text = chisel::json::to_string(&stats).unwrap();
    assert_eq!(
        stats.get("cross_shard_test_edges").and_then(|v| v.as_i64()),
        Some(0),
        "{text}"
    );
    let units = stats
        .get("code_units")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    assert!(units >= 2, "{text}");
    let bad = chisel::json::Value::object(vec![(
        "shard".into(),
        chisel::json::Value::String("missing".into()),
    )]);
    let err = engine.dispatch("analyze", &bad).unwrap();
    let text = chisel::json::to_string(&err).unwrap();
    assert!(
        text.contains("\"status\":\"error\"") || text.contains("unknown shard"),
        "{text}"
    );
}

#[test]
fn bulk_commit_is_skipped_for_co_change_and_solo_author_halves_threshold() {
    let dir = scratch("bulk");
    fs::create_dir_all(dir.join("src")).unwrap();
    for i in 0..51 {
        fs::write(dir.join(format!("src/b{i}.py")), "def b():\n    return 1\n").unwrap();
    }
    init_repo(&dir);
    commit_all(&dir, "bulk");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    let snap = plain_snapshot(&store.join("store"));
    assert!(
        snap.contains("\"co_changes\":[]") || snap.contains("\"co_changes\": []"),
        "bulk commit produced co-change pairs"
    );
    let min = chisel::impact::coupling_threshold(1);
    let expected = (min / 2).max(1);
    assert!(
        snap.contains(&format!("\"co_change_query_min\":\"{expected}\"")),
        "{snap}"
    );
}

#[test]
fn gitignored_tree_is_skipped_unless_env_set() {
    let dir = scratch("ignore");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("vendor")).unwrap();
    fs::write(dir.join(".gitignore"), "vendor/\n").unwrap();
    fs::write(dir.join("src/a.py"), "def a():\n    return 1\n").unwrap();
    fs::write(dir.join("vendor/v.py"), "def v():\n    return 1\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    let snap = plain_snapshot(&store.join("store"));
    assert!(snap.contains("src/a.py"), "{snap}");
    assert!(!snap.contains("vendor/v.py"), "ignored file was scanned");
    std::env::set_var("CHISEL_INCLUDE_IGNORED", "1");
    let store2 = dir.join("store2");
    let mut engine = chisel::Engine::open(&dir, Some(&store2)).unwrap();
    std::env::remove_var("CHISEL_INCLUDE_IGNORED");
    engine.analyze().unwrap();
    let snap2 = plain_snapshot(&store2.join("store"));
    assert!(
        snap2.contains("vendor/v.py"),
        "include-ignored did not scan vendor"
    );
}

#[test]
fn risk_map_sets_truncated_past_the_default_limit() {
    let dir = scratch("limit");
    fs::create_dir_all(dir.join("src")).unwrap();
    for i in 0..31 {
        fs::write(dir.join(format!("src/l{i}.py")), "def l():\n    return 1\n").unwrap();
    }
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    let result = engine
        .dispatch("risk_map", &chisel::json::Value::object(vec![]))
        .unwrap();
    let text = chisel::json::to_string(&result).unwrap();
    assert!(
        text.contains("\"truncated\":true") || text.contains("\"truncated\": true"),
        "{text}"
    );
}

#[test]
fn unimplemented_flag_exits_nonzero() {
    let bin = env!("CARGO_BIN_EXE_chisel");
    let dir = scratch("flag");
    fs::write(dir.join("a.py"), "def a():\n    return 1\n").unwrap();
    let out = Command::new(bin)
        .args(["--json", "analyze", "--not-a-chisel-flag", "--project-dir"])
        .arg(&dir)
        .output()
        .unwrap();
    assert_ne!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(
        text.contains("unimplemented") || text.contains("status=error"),
        "{text}"
    );
}

#[test]
fn one_new_commit_limits_blame_and_function_log() {
    let dir = scratch("commit");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/a.py"), "def a():\n    return 1\n").unwrap();
    fs::write(dir.join("src/b.py"), "def b():\n    return 2\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    fs::write(dir.join("src/a.py"), "def a():\n    return 3\n").unwrap();
    git(&dir, &["add", "src/a.py"]);
    let status = Command::new("git")
        .args(["commit", "-m", "touch-a"])
        .env("GIT_AUTHOR_DATE", "2024-04-01T00:00:00+00:00")
        .env("GIT_COMMITTER_DATE", "2024-04-01T00:00:00+00:00")
        .current_dir(&dir)
        .status()
        .unwrap();
    assert!(status.success());
    let log = Arc::new(Mutex::new(Vec::new()));
    engine.set_git_runner(recording_runner(Arc::clone(&log)));
    let update = engine.update().unwrap();
    let text = chisel::json::to_string(&update).unwrap();
    assert!(
        text.contains("\"new_commits\":1") || text.contains("\"new_commits\": 1"),
        "{text}"
    );
    let spawns = log.lock().unwrap().clone();
    // 0.27.0: the commits since the analysed HEAD, by range (`--since` missed merged lanes).
    assert!(
        spawns
            .iter()
            .any(|s| s.contains("log") && s.contains("..") && !s.contains("--since=")),
        "{spawns:?}"
    );
    // Function history comes from one `git log -p` scoped to the touched file (or `-L` per function).
    let history = |s: &&String| s.contains("-L:") || s.contains("log -p");
    assert!(
        spawns
            .iter()
            .filter(history)
            .any(|s| s.contains("src/a.py")),
        "{spawns:?}"
    );
    assert!(
        spawns
            .iter()
            .filter(|s| s.contains("blame") || history(s))
            .all(|s| !s.contains("src/b.py")),
        "{spawns:?}"
    );
}

#[test]
fn statuses_and_small_auto_update_and_queued_job() {
    let dir = scratch("status");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/a.py"), "def a():\n    return 1\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    // Never analysed: the first read analyses the project, then answers (0.26.0).
    let empty = engine
        .dispatch("diff_impact", &chisel::json::Value::object(vec![]))
        .unwrap();
    let text = chisel::json::to_string(&empty).unwrap();
    assert!(
        text.contains("analyzed_first") && text.contains("no_changes"),
        "{text}"
    );
    engine.analyze().unwrap();
    let none = engine
        .dispatch("diff_impact", &chisel::json::Value::object(vec![]))
        .unwrap();
    let text = chisel::json::to_string(&none).unwrap();
    assert!(text.contains("no_changes"), "{text}");
    let stale = engine.stale_tests().unwrap();
    let text = chisel::json::to_string(&stale).unwrap();
    assert!(
        text.contains("no_edges") || text.contains("stale_tests"),
        "{text}"
    );
    fs::write(dir.join("src/new.py"), "def n():\n    return 1\n").unwrap();
    // `auto_update: false` keeps the stale answer; unset, a small diff is indexed first (next release).
    let stale_db = engine
        .dispatch(
            "diff_impact",
            &chisel::json::Value::object(vec![(
                "auto_update".into(),
                chisel::json::Value::Bool(false),
            )]),
        )
        .unwrap();
    let text = chisel::json::to_string(&stale_db).unwrap();
    assert!(text.contains("stale_db"), "{text}");
    let refreshed = engine
        .dispatch("diff_impact", &chisel::json::Value::object(vec![]))
        .unwrap();
    let text = chisel::json::to_string(&refreshed).unwrap();
    assert!(
        !text.contains("stale_db") && text.contains("\"auto_updated\":[\"src/new.py\"]"),
        "{text}"
    );
    let suggested = engine
        .dispatch(
            "suggest_tests",
            &chisel::json::Value::object(vec![(
                "file_path".into(),
                chisel::json::Value::String("src/a.py".into()),
            )]),
        )
        .unwrap();
    let text = chisel::json::to_string(&suggested).unwrap();
    assert!(
        text.contains("direct")
            || text.contains("static_require")
            || text.contains("no_data")
            || text.contains("[]"),
        "{text}"
    );
    let _pace = JobPaceGuard::set("500");
    let job = engine.start_job("update").unwrap();
    let text = chisel::json::to_string(&job).unwrap();
    assert!(text.contains("queued"), "{text}");
    let blocked = engine
        .dispatch(
            "suggest_tests",
            &chisel::json::Value::object(vec![
                (
                    "file_path".into(),
                    chisel::json::Value::String("src/a.py".into()),
                ),
                ("auto_update".into(), chisel::json::Value::Bool(true)),
            ]),
        )
        .unwrap();
    let text = chisel::json::to_string(&blocked).unwrap();
    assert!(text.contains("background_job_running"), "{text}");
    let id = job.get("job_id").and_then(|v| v.as_str()).unwrap();
    engine.cancel_job_value(id);
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        let status = engine.job_status_value(id);
        if matches!(
            status.get("status").and_then(|v| v.as_str()),
            Some("cancelled" | "completed" | "failed")
        ) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(_pace);
}

#[test]
fn project_dir_env_and_stdio_call_and_long_prefix() {
    let dir = scratch("envdir");
    fs::create_dir_all(dir.join("pkg/web")).unwrap();
    fs::create_dir_all(dir.join("pkg")).unwrap();
    fs::write(dir.join("pkg/a.py"), "def a():\n    return 1\n").unwrap();
    fs::write(dir.join("pkg/web/w.py"), "def w():\n    return 2\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let bin = env!("CARGO_BIN_EXE_chisel");
    let out = Command::new(bin)
        .args(["--json", "analyze"])
        .env("CHISEL_PROJECT_DIR", &dir)
        .env("CHISEL_STORAGE_DIR", &store)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("code_files_scanned"), "{text}");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.set_shards(vec![
        ("pkg".into(), "pkg".into()),
        ("web".into(), "pkg/web".into()),
    ]);
    engine.analyze().unwrap();
    let web = fs::read_to_string(store.join("shards/web/store")).unwrap_or_default();
    let pkg = fs::read_to_string(store.join("shards/pkg/store")).unwrap_or_default();
    assert!(web.contains("\"file_path\":\"pkg/web/w.py\""), "{web}");
    assert!(
        !pkg.contains("\"file_path\":\"pkg/web/w.py\""),
        "longest prefix lost"
    );
    let missing = Command::new(bin)
        .args(["--json", "suggest-tests"])
        .env("CHISEL_PROJECT_DIR", &dir)
        .env("CHISEL_STORAGE_DIR", &store)
        .output()
        .unwrap();
    assert_ne!(missing.status.code(), Some(0));
    let init = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}";
    let call = b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"stats\",\"arguments\":{}}}";
    fn frame(body: &[u8]) -> Vec<u8> {
        let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
        out.extend_from_slice(body);
        out
    }
    let mut child = Command::new(bin)
        .args(["serve-mcp"])
        .env("CHISEL_PROJECT_DIR", &dir)
        .env("CHISEL_STORAGE_DIR", &store)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        let stdin = child.stdin.as_mut().unwrap();
        stdin.write_all(&frame(init)).unwrap();
        stdin.write_all(&frame(call)).unwrap();
    }
    let output = child.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("\"result\""), "{text}");
    assert!(text.contains("next_steps"), "{text}");
}

#[cfg(unix)]
#[test]
fn chisel_run_pytest_flushes_once() {
    let dir = scratch("pyflush");
    fs::write(dir.join("a.py"), "def a():\n    return 1\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let bin = env!("CARGO_BIN_EXE_chisel");
    let _ = Command::new(bin)
        .args(["--json", "analyze", "--project-dir"])
        .arg(&dir)
        .arg("--storage-dir")
        .arg(&store)
        .status();
    let before = plain_snapshot(&store.join("store"));
    let gen_before = before
        .split("\"generation\":")
        .nth(1)
        .and_then(|s| s.split([',', '}']).next())
        .unwrap_or("0")
        .trim()
        .parse::<i64>()
        .unwrap_or(0);
    let pytest = dir.join("pytest");
    fs::write(&pytest, "#!/bin/sh\necho 'tests/test_a.py::test_ok PASSED'\necho 'tests/test_a.py::test_bad FAILED'\nexit 1\n").unwrap();
    let _ = Command::new("chmod").arg("+x").arg(&pytest).status();
    let out = Command::new(bin)
        .args(["run", "--project-dir"])
        .arg(&dir)
        .arg("--storage-dir")
        .arg(&store)
        .arg("--")
        .arg(&pytest)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let after = plain_snapshot(&store.join("store"));
    let gen_after = after
        .split("\"generation\":")
        .nth(1)
        .and_then(|s| s.split([',', '}']).next())
        .unwrap_or("0")
        .trim()
        .parse::<i64>()
        .unwrap_or(0);
    assert_eq!(
        gen_after,
        gen_before + 1,
        "before {gen_before} after {gen_after}"
    );
    assert!(
        after.contains("test_ok") && after.contains("test_bad"),
        "{after}"
    );
}

#[test]
fn working_tree_reads_sources_only_when_set() {
    let dir = scratch("wt");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("src/a.ts"),
        "export function add(a, b) { return a + b; }\n",
    )
    .unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    engine.source_reads = 0;
    engine
        .dispatch("risk_map", &chisel::json::Value::object(vec![]))
        .unwrap();
    assert_eq!(engine.source_reads, 0);
    engine
        .dispatch(
            "risk_map",
            &chisel::json::Value::object(vec![(
                "working_tree".into(),
                chisel::json::Value::Bool(true),
            )]),
        )
        .unwrap();
    assert!(engine.source_reads > 0);
}

#[test]
fn auto_update_under_50_refreshes() {
    let dir = scratch("autosmall");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/a.py"), "def a():\n    return 1\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    fs::write(dir.join("src/b.py"), "def b():\n    return 2\n").unwrap();
    let result = engine
        .dispatch(
            "diff_impact",
            &chisel::json::Value::object(vec![(
                "auto_update".into(),
                chisel::json::Value::Bool(true),
            )]),
        )
        .unwrap();
    let text = chisel::json::to_string(&result).unwrap();
    assert!(
        !text.contains("stale_db"),
        "auto_update returned the pre-update body: {text}"
    );
    assert!(!text.contains("auto_update_skip_reason"), "{text}");
    let snap = plain_snapshot(&store.join("store"));
    assert!(snap.contains("src/b.py"), "{snap}");
}

#[test]
fn source_only_update_keeps_untouched_test_edges() {
    let dir = scratch("edges");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("tests")).unwrap();
    fs::write(dir.join("src/a.py"), "def a():\n    return 1\n").unwrap();
    fs::write(dir.join("src/b.py"), "def b():\n    return 2\n").unwrap();
    fs::write(
        dir.join("tests/test_b.py"),
        "from src.b import b\n\ndef test_b():\n    assert b() == 2\n",
    )
    .unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    let before = plain_snapshot(&store.join("store"));
    assert!(before.contains("tests/test_b.py:test_b"), "{before}");
    engine.source_reads = 0;
    fs::write(dir.join("src/a.py"), "def a():\n    return 3\n").unwrap();
    let update = engine.update().unwrap();
    let text = chisel::json::to_string(&update).unwrap();
    assert!(
        text.contains("\"edge_rebuild_skipped\":true")
            || text.contains("\"edge_rebuild_skipped\": true"),
        "{text}"
    );
    assert_eq!(
        engine.source_reads, 0,
        "untouched test file was opened during update"
    );
    let after = plain_snapshot(&store.join("store"));
    assert!(
        after.contains("tests/test_b.py:test_b"),
        "test edge disappeared: {after}"
    );
}

#[test]
fn commit_after_dirty_analyze_replaces_blame() {
    let dir = scratch("reblame");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/a.py"), "def a():\n    return 1\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let dirty = "def a():\n    return 2\n";
    fs::write(dir.join("src/a.py"), dirty).unwrap();
    let line_len = dirty.lines().count() as i64;
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    let before = plain_snapshot(&store.join("store"));
    assert!(
        before.contains("Not Committed Yet"),
        "dirty analyze did not record uncommitted blame: {before}"
    );
    commit_all(&dir, "commit dirty");
    let log = Arc::new(Mutex::new(Vec::new()));
    engine.set_git_runner(recording_runner(Arc::clone(&log)));
    engine.update().unwrap();
    let spawns = log.lock().unwrap().clone();
    let blames: Vec<_> = spawns
        .iter()
        .filter(|s| s.contains("blame") && s.contains("src/a.py"))
        .cloned()
        .collect();
    assert!(
        blames.len() <= 1,
        "update blamed src/a.py more than once: {spawns:?}"
    );
    let owned = engine
        .dispatch(
            "ownership",
            &chisel::json::Value::object(vec![(
                "file_path".into(),
                chisel::json::Value::String("src/a.py".into()),
            )]),
        )
        .unwrap();
    let rows = owned.as_array().expect("ownership rows");
    let line_count: i64 = rows
        .iter()
        .map(|row| row.get("line_count").and_then(|v| v.as_i64()).unwrap_or(0))
        .sum();
    assert_eq!(line_count, line_len, "{owned:?}");
    let text = chisel::json::to_string(&owned).unwrap();
    assert!(!text.contains("Not Committed Yet"), "{text}");
    let snap = plain_snapshot(&store.join("store"));
    assert!(!snap.contains("Not Committed Yet"), "{snap}");
}

fn unit_churn_count(snap: &str, file: &str) -> usize {
    let doc = chisel::json::parse(snap).unwrap();
    doc.get("churn")
        .and_then(|v| v.as_array())
        .unwrap()
        .iter()
        .filter(|row| {
            row.get("file_path").and_then(|v| v.as_str()) == Some(file)
                && !row
                    .get("unit_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .is_empty()
        })
        .count()
}

#[test]
fn renamed_source_drops_stale_edges_and_replaces_unit_churn() {
    let dir = scratch("rename");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("tests")).unwrap();
    fs::write(dir.join("src/a.py"), "def a():\n    return 1\n").unwrap();
    fs::write(dir.join("src/b.py"), "def b():\n    return 2\n").unwrap();
    fs::write(
        dir.join("tests/test_a.py"),
        "from src.a import a\n\ndef test_a():\n    assert a() == 1\n",
    )
    .unwrap();
    fs::write(
        dir.join("tests/test_b.py"),
        "from src.b import b\n\ndef test_b():\n    assert b() == 2\n",
    )
    .unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    let analyzed = plain_snapshot(&store.join("store"));
    assert!(
        analyzed.contains("\"code_id\":\"src/a.py:a:function\""),
        "{analyzed}"
    );
    let before_units = unit_churn_count(&analyzed, "src/a.py");
    assert!(before_units >= 1, "{analyzed}");
    fs::write(dir.join("src/a.py"), "def a():\n    return 3\n").unwrap();
    engine.update().unwrap();
    let same_name = plain_snapshot(&store.join("store"));
    assert_eq!(
        unit_churn_count(&same_name, "src/a.py"),
        before_units,
        "unit churn rows stacked: {same_name}"
    );
    fs::write(dir.join("src/a.py"), "def a():\n    return 4\n").unwrap();
    engine.update().unwrap();
    let second = plain_snapshot(&store.join("store"));
    assert_eq!(
        unit_churn_count(&second, "src/a.py"),
        before_units,
        "second update stacked unit churn: {second}"
    );
    engine.source_reads = 0;
    fs::write(dir.join("src/a.py"), "def renamed():\n    return 1\n").unwrap();
    let update = engine.update().unwrap();
    let text = chisel::json::to_string(&update).unwrap();
    assert!(
        !text.contains("\"edge_rebuild_skipped\":true")
            && !text.contains("\"edge_rebuild_skipped\": true"),
        "{text}"
    );
    let after = plain_snapshot(&store.join("store"));
    assert!(
        !after.contains("src/a.py:a:function"),
        "stale edge target survived: {after}"
    );
    assert!(after.contains("src/a.py:renamed:function"), "{after}");
    assert!(
        after.contains("\"code_id\":\"src/b.py:b:function\""),
        "unrelated edge was dropped: {after}"
    );
    assert!(engine.source_reads > 0, "covering test was not rematched");
    let covering_reads = engine.source_reads;
    engine.source_reads = 0;
    fs::write(dir.join("src/b.py"), "def b():\n    return 9\n").unwrap();
    engine.update().unwrap();
    let touched_b = plain_snapshot(&store.join("store"));
    assert!(
        touched_b.contains("\"code_id\":\"src/b.py:b:function\""),
        "{touched_b}"
    );
    assert!(
        engine.source_reads > 0 && engine.source_reads <= covering_reads,
        "untouched test_a was reread: {}",
        engine.source_reads
    );
}

#[test]
fn update_recomputes_co_changes_after_new_commit() {
    let dir = scratch("cocommit");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/a.py"), "def a():\n    return 1\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    fs::write(dir.join("src/b.py"), "def b():\n    return 2\n").unwrap();
    fs::write(dir.join("src/a.py"), "def a():\n    return 3\n").unwrap();
    commit_all(&dir, "pair");
    engine.update().unwrap();
    let snap = plain_snapshot(&store.join("store"));
    assert!(
        snap.contains("src/a.py") && snap.contains("src/b.py"),
        "{snap}"
    );
    assert!(
        snap.contains("\"co_commit_count\""),
        "new commit did not recompute co_changes: {snap}"
    );
}

#[test]
fn impact_emits_co_change_and_import_graph() {
    let dir = scratch("sources");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("tests")).unwrap();
    fs::write(dir.join("src/a.py"), "def a():\n    return 1\n").unwrap();
    fs::write(dir.join("src/b.py"), "def b():\n    return 2\n").unwrap();
    fs::write(
        dir.join("tests/test_b.py"),
        "from src.b import b\n\ndef test_b():\n    assert b() == 2\n",
    )
    .unwrap();
    init_repo(&dir);
    commit_all(&dir, "coupled");
    fs::write(
        dir.join("src/c.py"),
        "from src.a import a\n\ndef c():\n    return a()\n",
    )
    .unwrap();
    fs::write(
        dir.join("tests/test_c.py"),
        "from src.c import c\n\ndef test_c():\n    assert c() == 1\n",
    )
    .unwrap();
    commit_all(&dir, "importer");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    let args = chisel::json::Value::object(vec![(
        "files".into(),
        chisel::json::Value::Array(vec![chisel::json::Value::String("src/a.py".into())]),
    )]);
    let result = engine.dispatch("impact", &args).unwrap();
    let text = chisel::json::to_string(&result).unwrap();
    assert!(
        text.contains("\"source\":\"co_change\"") || text.contains("\"source\": \"co_change\""),
        "{text}"
    );
    assert!(text.contains("test_b"), "{text}");
    assert!(
        text.contains("\"source\":\"import_graph\"")
            || text.contains("\"source\": \"import_graph\""),
        "{text}"
    );
    assert!(text.contains("test_c"), "{text}");
}

#[test]
fn suggest_without_edges_uses_fallback_and_untracked_uses_working_tree() {
    let dir = scratch("fallback");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("tests")).unwrap();
    fs::write(dir.join("src/lonely.py"), "def lonely():\n    return 1\n").unwrap();
    fs::write(
        dir.join("tests/test_widget.py"),
        "def test_widget():\n    assert True\n",
    )
    .unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    let suggest = engine
        .dispatch(
            "suggest_tests",
            &chisel::json::Value::object(vec![(
                "file_path".into(),
                chisel::json::Value::String("src/lonely.py".into()),
            )]),
        )
        .unwrap();
    let text = chisel::json::to_string(&suggest).unwrap();
    assert!(
        text.contains("\"source\":\"fallback\"") || text.contains("\"source\": \"fallback\""),
        "{text}"
    );
    fs::write(dir.join("src/widget.py"), "def widget():\n    return 1\n").unwrap();
    engine.update().unwrap();
    let diff = engine
        .dispatch("diff_impact", &chisel::json::Value::object(vec![]))
        .unwrap();
    let text = chisel::json::to_string(&diff).unwrap();
    assert!(
        text.contains("\"source\":\"working_tree\"")
            || text.contains("\"source\": \"working_tree\""),
        "{text}"
    );
}

#[test]
fn suggest_tests_reads_disk_only_when_working_tree() {
    let dir = scratch("suggestdisk");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("tests")).unwrap();
    fs::write(dir.join("src/a.py"), "def a():\n    return 1\n").unwrap();
    fs::write(
        dir.join("tests/test_a.py"),
        "from src.a import a\n\ndef test_a():\n    assert a() == 1\n",
    )
    .unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    engine.source_reads = 0;
    engine
        .dispatch(
            "suggest_tests",
            &chisel::json::Value::object(vec![(
                "file_path".into(),
                chisel::json::Value::String("src/a.py".into()),
            )]),
        )
        .unwrap();
    assert_eq!(
        engine.source_reads, 0,
        "suggest_tests read test sources without working_tree"
    );
    engine
        .dispatch(
            "suggest_tests",
            &chisel::json::Value::object(vec![
                (
                    "file_path".into(),
                    chisel::json::Value::String("src/a.py".into()),
                ),
                ("working_tree".into(), chisel::json::Value::Bool(true)),
            ]),
        )
        .unwrap();
    assert!(
        engine.source_reads > 0,
        "working_tree suggest_tests did not read test sources"
    );
}

#[test]
fn shards_toml_expands_dir_glob_on_open() {
    let dir = scratch("shtoml");
    fs::create_dir_all(dir.join("packages/web")).unwrap();
    fs::create_dir_all(dir.join("packages/api")).unwrap();
    fs::create_dir_all(dir.join(".chisel")).unwrap();
    fs::write(
        dir.join(".chisel/shards.toml"),
        "shards = [\"packages/*\"]\n",
    )
    .unwrap();
    fs::write(dir.join("packages/web/a.py"), "def a():\n    return 1\n").unwrap();
    fs::write(dir.join("packages/api/b.py"), "def b():\n    return 2\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let prev = std::env::var("CHISEL_SHARDS").ok();
    std::env::remove_var("CHISEL_SHARDS");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    if let Some(value) = prev {
        std::env::set_var("CHISEL_SHARDS", value);
    }
    let names: Vec<String> = engine.shards.iter().map(|(name, _)| name.clone()).collect();
    assert!(names.iter().any(|name| name == "packages/web"), "{names:?}");
    assert!(names.iter().any(|name| name == "packages/api"), "{names:?}");
    engine.analyze().unwrap();
    assert!(
        store.join("shards/packages/web/store").exists(),
        "web shard store missing"
    );
    assert!(
        store.join("shards/packages/api/store").exists(),
        "api shard store missing"
    );
}

#[test]
fn unscoped_reads_aggregate_and_update_uses_longest_prefix() {
    let dir = scratch("agg");
    fs::create_dir_all(dir.join("frontend")).unwrap();
    fs::create_dir_all(dir.join("frontend/web")).unwrap();
    fs::write(dir.join("frontend/a.py"), "def a():\n    return 1\n").unwrap();
    fs::write(dir.join("frontend/web/w.py"), "def w():\n    return 2\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.set_shards(vec![
        ("frontend".into(), "frontend".into()),
        ("frontend/web".into(), "frontend/web".into()),
    ]);
    engine.analyze().unwrap();
    let risk = engine.risk_map().unwrap();
    let text = chisel::json::to_string(&risk).unwrap();
    assert!(text.contains("frontend/a.py"), "{text}");
    assert!(text.contains("frontend/web/w.py"), "{text}");
    assert_eq!(
        risk.get("_meta")
            .and_then(|m| m.get("cross_shard_test_edges"))
            .and_then(|v| v.as_i64()),
        Some(0),
        "{text}"
    );
    let gaps = engine
        .dispatch("test_gaps", &chisel::json::Value::object(vec![]))
        .unwrap();
    let gaps_text = chisel::json::to_string(&gaps).unwrap();
    assert!(
        gaps_text.contains("frontend/a.py") && gaps_text.contains("frontend/web/w.py"),
        "{gaps_text}"
    );
    fs::write(dir.join("frontend/web/w.py"), "def w():\n    return 9\n").unwrap();
    let update = engine.update().unwrap();
    let update_text = chisel::json::to_string(&update).unwrap();
    assert!(
        update_text.contains("\"files_updated\":1") || update_text.contains("\"files_updated\": 1"),
        "{update_text}"
    );
    let web = plain_snapshot(&store.join("shards/frontend/web/store"));
    let front = plain_snapshot(&store.join("shards/frontend/store"));
    let root = fs::read_to_string(store.join("store")).unwrap_or_default();
    let new_hash = chisel::hash::sha256_hex(b"def w():\n    return 9\n");
    assert!(
        web.contains("\"file_path\":\"frontend/web/w.py\"") && web.contains(&new_hash),
        "longest prefix did not store the updated file: {web}"
    );
    assert!(
        !front.contains("\"file_path\":\"frontend/web/w.py\""),
        "shorter prefix stored the longer-prefix file"
    );
    assert!(
        !root.contains("\"file_path\":\"frontend/web/w.py\""),
        "root snapshot stored a shard file"
    );
    let diff = engine.diff_impact().unwrap();
    let diff_text = chisel::json::to_string(&diff).unwrap();
    assert!(!diff_text.contains("stale_db"), "{diff_text}");
}

#[test]
fn git_pool_overlaps_at_most_eight_and_merges_in_path_order() {
    let dir = scratch("pool");
    fs::create_dir_all(dir.join("src")).unwrap();
    for i in 0..12 {
        fs::write(
            dir.join(format!("src/f{i:02}.py")),
            format!("def f{i}():\n    return {i}\n"),
        )
        .unwrap();
    }
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let log = Arc::new(Mutex::new(Vec::new()));
    let inflight = Arc::new(AtomicUsize::new(0));
    let max_seen = Arc::new(AtomicUsize::new(0));
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    // The per-function spawn path, which files the history stream cannot replay still use.
    engine.history_stream = false;
    engine.set_git_runner(overlap_runner(
        Arc::clone(&log),
        Arc::clone(&inflight),
        Arc::clone(&max_seen),
    ));
    engine.analyze().unwrap();
    let peak = max_seen.load(Ordering::SeqCst);
    assert!(peak > 1 && peak <= 8, "in-flight git peak {peak}");
    let spawns = log.lock().unwrap().clone();
    let logged = spawns.iter().filter(|s| s.contains("-L:")).count();
    let blamed = spawns.iter().filter(|s| s.contains("blame")).count();
    assert_eq!(logged, 12, "{spawns:?}");
    assert_eq!(blamed, 12, "{spawns:?}");
    let first = churn_signature(&plain_snapshot(&store.join("store")));
    let file_rows = first
        .iter()
        .filter(|row| row.contains("||") || row.split('|').nth(1).unwrap_or("x").is_empty())
        .count();
    let unit_at = first
        .iter()
        .position(|row| !row.split('|').nth(1).unwrap_or("").is_empty())
        .unwrap();
    assert!(file_rows >= 12, "{first:?}");
    assert!(first[..unit_at]
        .iter()
        .all(|row| row.split('|').nth(1).unwrap_or("x").is_empty()));
    max_seen.store(0, Ordering::SeqCst);
    engine.analyze().unwrap();
    let second = churn_signature(&plain_snapshot(&store.join("store")));
    assert_eq!(first, second);
    let snap = plain_snapshot(&store.join("store"));
    assert!(
        snap.contains("\"branch_co_changes\":[]") || snap.contains("\"branch_co_changes\": []"),
        "{snap}"
    );
    assert!(
        snap.contains("branch_coupling_commits") && snap.contains("\"0\""),
        "{snap}"
    );
}

fn commit_as(dir: &Path, msg: &str, author: &str, date: &str) {
    git(dir, &["add", "-A"]);
    let status = Command::new("git")
        .args(["commit", "-m", msg])
        .env("GIT_AUTHOR_NAME", author)
        .env("GIT_AUTHOR_EMAIL", format!("{author}@example.com"))
        .env("GIT_COMMITTER_NAME", author)
        .env("GIT_COMMITTER_EMAIL", format!("{author}@example.com"))
        .env("GIT_AUTHOR_DATE", date)
        .env("GIT_COMMITTER_DATE", date)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "{msg}");
}

#[test]
fn feature_branch_co_change_feeds_risk_and_matches_python() {
    let dir = scratch("branch");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/c.py"), "def c():\n    return 1\n").unwrap();
    init_repo(&dir);
    for i in 0..8 {
        let author = if i % 2 == 0 { "Ada" } else { "Bea" };
        let text = fs::read_to_string(dir.join("src/c.py")).unwrap();
        fs::write(dir.join("src/c.py"), format!("{text}\n# {i}\n")).unwrap();
        commit_as(
            &dir,
            &format!("c{i}"),
            author,
            &format!("2024-03-{:02}T00:00:00+00:00", i + 1),
        );
    }
    git(&dir, &["checkout", "-b", "feature"]);
    fs::write(dir.join("src/a.py"), "def a():\n    return 1\n").unwrap();
    fs::write(dir.join("src/b.py"), "def b():\n    return 2\n").unwrap();
    commit_as(&dir, "pair", "Ada", "2024-04-01T00:00:00+00:00");
    let store = dir.join("store");
    let now = include_str!("fixtures/oracle/clock.txt").trim();
    let bin = env!("CARGO_BIN_EXE_chisel");
    let analyze = Command::new(bin)
        .args(["analyze", ".", "--project-dir"])
        .arg(&dir)
        .arg("--storage-dir")
        .arg(&store)
        .arg("--json")
        .env("CHISEL_NOW", now)
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        analyze.status.success(),
        "{}",
        String::from_utf8_lossy(&analyze.stderr)
    );
    let snap = plain_snapshot(&store.join("store"));
    assert!(
        snap.contains("\"file_a\":\"src/a.py\"") && snap.contains("\"file_b\":\"src/b.py\""),
        "{snap}"
    );
    let risk = Command::new(bin)
        .args(["risk-map", "--project-dir"])
        .arg(&dir)
        .arg("--storage-dir")
        .arg(&store)
        .arg("--json")
        .env("CHISEL_NOW", now)
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        risk.status.success(),
        "{}",
        String::from_utf8_lossy(&risk.stderr)
    );
    let mut got = chisel::json::parse(&String::from_utf8_lossy(&risk.stdout)).unwrap();
    // 0.28.0 Contract 5 adds risk_tier, elevation_reasons, verification_contract; verify and strip
    // before comparing against the frozen 0.15.1 oracle fixture.
    assert!(matches!(
        got.get("risk_tier").and_then(|v| v.as_str()),
        Some("R0" | "R1" | "R2")
    ));
    assert!(got
        .get("verification_contract")
        .and_then(|v| v.as_object())
        .is_some());
    if let Some(pairs) = got.as_object_mut() {
        pairs.retain(|(k, _)| {
            !matches!(
                k.as_str(),
                "risk_tier" | "elevation_reasons" | "verification_contract"
            )
        });
    }
    if let Some(chisel::json::Value::Array(rows)) = got.get_mut("files") {
        for row in rows.iter_mut() {
            assert!(matches!(
                row.get("risk_tier").and_then(|v| v.as_str()),
                Some("R0" | "R1" | "R2")
            ));
            if let Some(pairs) = row.as_object_mut() {
                pairs.retain(|(k, _)| !matches!(k.as_str(), "risk_tier" | "elevation_reasons"));
            }
        }
    }
    let mut want =
        chisel::json::parse(include_str!("fixtures/oracle/feature-risk-map.json")).unwrap();
    if let Some(chisel::json::Value::Array(rows)) = want.get_mut("files") {
        for row in rows.iter_mut() {
            *row = chisel::impact::compact_risk_row(row);
        }
    }
    assert_eq!(got, want, "{}", String::from_utf8_lossy(&risk.stdout));
}

#[test]
fn jest_blocks_and_require_confidence_match_python() {
    let src = "\
describe.only('suite', () => {});\n\
it.skip('one', () => {});\n\
test.todo('two', () => {});\n\
const MODULE = './calc';\n\
require(MODULE);\n\
require(unknownName);\n\
require(`./${name}`);\n\
require('./' + name);\n\
require(flag ? './prod' : './dev');\n\
new Function('return require(\"x\")');\n\
function add() { return 1; }\n";
    let units = chisel::extract::extract_code_units("src/calc.test.js", src);
    let kinds: Vec<(String, String)> = units
        .iter()
        .map(|u| (u.name.clone(), u.unit_type.clone()))
        .collect();
    assert!(
        kinds.iter().any(|(n, t)| n == "suite" && t == "test_suite"),
        "{kinds:?}"
    );
    assert!(
        kinds.iter().any(|(n, t)| n == "one" && t == "test_case"),
        "{kinds:?}"
    );
    assert!(
        kinds.iter().any(|(n, t)| n == "two" && t == "test_case"),
        "{kinds:?}"
    );
    let deps = chisel::extract::extract_deps("src/calc.test.js", src);
    assert!(
        deps.iter().any(|d| d.dep_type == "tainted_import"
            && (d.confidence - 1.0).abs() < 1e-9
            && d.module_path.as_deref() == Some("./calc")),
        "{deps:?}"
    );
    assert!(
        deps.iter()
            .any(|d| d.name == "require(unknownName)" && (d.confidence - 0.3).abs() < 1e-9),
        "{deps:?}"
    );
    assert!(
        deps.iter()
            .any(|d| (d.confidence - 0.4).abs() < 1e-9
                && d.module_path.as_deref() == Some("./${name}")),
        "{deps:?}"
    );
    assert!(
        deps.iter()
            .any(|d| (d.confidence - 0.2).abs() < 1e-9 && d.name.contains('+')),
        "{deps:?}"
    );
    assert!(
        deps.iter().any(|d| (d.confidence - 0.3).abs() < 1e-9
            && d.module_path.as_deref() == Some("./prod|./dev")),
        "{deps:?}"
    );
    assert!(
        deps.iter()
            .any(|d| d.dep_type == "eval_import" && d.confidence == 0.0),
        "{deps:?}"
    );
    let frozen = chisel::json::parse(include_str!("fixtures/oracle/jest-deps.json")).unwrap();
    let rows = frozen.as_array().unwrap();
    for row in rows {
        let ty = row.get("dep_type").and_then(|v| v.as_str()).unwrap_or("");
        let conf = row
            .get("confidence")
            .and_then(|v| v.as_f64())
            .unwrap_or(1.0);
        let module = row
            .get("module_path")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        assert!(
            deps.iter().any(|d| d.dep_type == ty
                && (d.confidence - conf).abs() < 1e-9
                && d.module_path.clone().unwrap_or_default() == module),
            "missing frozen dep {ty} {conf} {module} in {deps:?}"
        );
    }
}

#[test]
fn record_result_changes_failure_rate_and_instability() {
    let dir = scratch("fail");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("tests")).unwrap();
    fs::write(
        dir.join("src/calc.py"),
        "def add(a, b):\n    return a + b\n",
    )
    .unwrap();
    fs::write(
        dir.join("tests/test_calc.py"),
        "from src.calc import add\n\ndef test_add():\n    assert add(1, 1) == 2\n",
    )
    .unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    let before = engine.suggest_tests("src/calc.py").unwrap();
    let row = before
        .as_array()
        .and_then(|a| a.first())
        .expect("suggestion");
    let tid = row
        .get("test_id")
        .and_then(|v| v.as_str())
        .unwrap()
        .to_string();
    let before_rel = row.get("relevance").and_then(|v| v.as_f64()).unwrap();
    assert!(before_rel > 0.0, "{before_rel}");
    assert_eq!(row.get("failure_rate").and_then(|v| v.as_f64()), Some(0.0));
    engine.record_result(&tid, false).unwrap();
    let after = engine.suggest_tests("src/calc.py").unwrap();
    let again = after
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r.get("test_id").and_then(|v| v.as_str()) == Some(tid.as_str()))
        .unwrap();
    let after_rel = again.get("relevance").and_then(|v| v.as_f64()).unwrap();
    assert!(
        (again.get("failure_rate").and_then(|v| v.as_f64()).unwrap() - 1.0).abs() < 1e-9,
        "{again:?}"
    );
    assert!(after_rel > before_rel, "{before_rel} -> {after_rel}");
    let risk = engine.risk_map().unwrap();
    let text = chisel::json::to_string(&risk).unwrap();
    assert!(
        text.contains("\"test_instability\":1") || text.contains("\"test_instability\": 1"),
        "{text}"
    );
}

#[cfg(unix)]
fn write_exec(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    let status = Command::new("chmod")
        .args(["+x"])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

#[cfg(unix)]
#[test]
fn extractor_failure_falls_back_and_success_replaces_units() {
    let dir = scratch("ext");
    fs::write(dir.join("a.py"), "def a():\n    return 1\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let bad = dir.join("bad.sh");
    let nope = dir.join("nope.sh");
    let ok = dir.join("ok.sh");
    write_exec(&bad, "#!/bin/sh\ncat >/dev/null\nexit 1\n");
    write_exec(&nope, "#!/bin/sh\ncat >/dev/null\nprintf 'nope\\n'\n");
    write_exec(&ok, "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' '[{\"name\":\"from_extractor\",\"unit_type\":\"function\",\"line_start\":1,\"line_end\":2}]'\n");
    let bin = env!("CARGO_BIN_EXE_chisel");
    let run = |script: &Path, store: &Path| {
        Command::new(bin)
            .env("CHISEL_EXTRACTOR", script)
            .args(["analyze", ".", "--project-dir"])
            .arg(&dir)
            .arg("--storage-dir")
            .arg(store)
            .arg("--json")
            .current_dir(&dir)
            .output()
            .unwrap()
    };
    let failed = run(&bad, &dir.join("bad-store"));
    let failed_out = String::from_utf8_lossy(&failed.stdout);
    assert!(
        failed.status.success(),
        "{}",
        String::from_utf8_lossy(&failed.stderr)
    );
    assert!(failed_out.contains("extractor_warnings"), "{failed_out}");
    assert!(
        failed_out.contains("CHISEL_EXTRACTOR failed"),
        "{failed_out}"
    );
    let snap = plain_snapshot(&dir.join("bad-store/store"));
    assert!(
        snap.contains("\"name\":\"a\""),
        "builtin fallback missing: {snap}"
    );
    let junk = run(&nope, &dir.join("nope-store"));
    let junk_out = String::from_utf8_lossy(&junk.stdout);
    assert!(
        junk.status.success() && junk_out.contains("bad JSON"),
        "{junk_out}"
    );
    let snap = plain_snapshot(&dir.join("nope-store/store"));
    assert!(snap.contains("\"name\":\"a\""), "{snap}");
    let custom = run(&ok, &dir.join("ok-store"));
    assert!(
        custom.status.success(),
        "{}",
        String::from_utf8_lossy(&custom.stderr)
    );
    let custom_out = String::from_utf8_lossy(&custom.stdout);
    assert!(!custom_out.contains("extractor_warnings"), "{custom_out}");
    let snap = plain_snapshot(&dir.join("ok-store/store"));
    assert!(snap.contains("from_extractor"), "{snap}");
    assert!(
        !snap.contains("\"name\":\"a\""),
        "builtin unit leaked: {snap}"
    );
}

#[cfg(unix)]
#[test]
fn extensions_toml_runs_an_external_program_without_an_env_var() {
    let dir = scratch("ext-toml");
    fs::create_dir_all(dir.join(".chisel")).unwrap();
    fs::create_dir_all(dir.join("tools")).unwrap();
    fs::write(dir.join("a.py"), "def a():\n    return 1\n").unwrap();
    let script = dir.join("tools/extract.sh");
    write_exec(
        &script,
        "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' '[{\"name\":\"from_toml\",\"unit_type\":\"function\",\"line_start\":1,\"line_end\":2}]'\n",
    );
    fs::write(
        dir.join(".chisel/extensions.toml"),
        "[tools]\nextractor = \"tools/extract.sh\"\n",
    )
    .unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let bin = env!("CARGO_BIN_EXE_chisel");
    let out = Command::new(bin)
        .args([
            "analyze",
            ".",
            "--allow-repo-extractor",
            "--json",
            "--project-dir",
        ])
        .arg(&dir)
        .arg("--storage-dir")
        .arg(dir.join("store"))
        .env_remove("CHISEL_EXTRACTOR")
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("extractor_warnings"), "{text}");
    let snap = plain_snapshot(&dir.join("store/store"));
    assert!(snap.contains("from_toml"), "{snap}");
    assert!(!snap.contains("\"name\":\"a\""), "{snap}");
}

#[cfg(unix)]
#[test]
fn repo_extractor_is_skipped_unless_allowed() {
    let dir = scratch("ext-skip");
    fs::create_dir_all(dir.join(".chisel")).unwrap();
    let marker = dir.join("ran.txt");
    let script = dir.join("run.sh");
    let body = format!("#!/bin/sh\ncat >/dev/null\nprintf ran > '{}'\nprintf '%s\\n' '[{{\"name\":\"x\",\"unit_type\":\"function\",\"line_start\":1,\"line_end\":1}}]'\n", marker.display());
    write_exec(&script, &body);
    fs::write(dir.join("a.py"), "def a():\n    return 1\n").unwrap();
    fs::write(
        dir.join(".chisel/extensions.toml"),
        "[tools]\nextractor = \"run.sh\"\n",
    )
    .unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let bin = env!("CARGO_BIN_EXE_chisel");
    let out = Command::new(bin)
        .args(["analyze", ".", "--json", "--project-dir"])
        .arg(&dir)
        .arg("--storage-dir")
        .arg(dir.join("store"))
        .env_remove("CHISEL_EXTRACTOR")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("repo extractor skipped"), "{text}");
    assert!(!marker.exists(), "default analyze ran the repo program");
    let snap = plain_snapshot(&dir.join("store/store"));
    assert!(snap.contains("\"name\":\"a\""), "{snap}");
}

#[test]
fn diff_ref_starting_with_dash_does_not_reach_git() {
    let dir = scratch("ref");
    fs::write(dir.join("a.py"), "def a():\n    return 1\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let marker = dir.join("pwn.txt");
    let bin = env!("CARGO_BIN_EXE_chisel");
    let out = Command::new(bin)
        .args([
            "diff-impact",
            "--ref",
            &format!("--output={}", marker.display()),
            "--project-dir",
        ])
        .arg(&dir)
        .arg("--storage-dir")
        .arg(dir.join("store"))
        .arg("--json")
        .output()
        .unwrap();
    assert!(
        !out.status.success() || String::from_utf8_lossy(&out.stdout).contains("error"),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(!marker.exists(), "git created {}", marker.display());
}

#[test]
fn update_drops_deleted_and_renamed_files() {
    let dir = scratch("rm");
    fs::create_dir_all(dir.join("tests")).unwrap();
    fs::write(dir.join("a.py"), "def a():\n    return 1\n").unwrap();
    fs::write(dir.join("b.py"), "def b():\n    return 2\n").unwrap();
    fs::write(dir.join("tests/test_ab.py"), "from a import a\nfrom b import b\n\ndef test_a():\n    assert a() == 1\n\ndef test_b():\n    assert b() == 2\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    fs::remove_file(dir.join("b.py")).unwrap();
    fs::rename(dir.join("a.py"), dir.join("a2.py")).unwrap();
    fs::write(
        dir.join("tests/test_ab.py"),
        "from a2 import a\n\ndef test_a():\n    assert a() == 1\n",
    )
    .unwrap();
    commit_all(&dir, "rename");
    let summary = engine.update().unwrap();
    let text = chisel::json::to_string(&summary).unwrap();
    assert!(
        !text.contains("\"edge_rebuild_skipped\": true")
            && !text.contains("\"edge_rebuild_skipped\":true"),
        "{text}"
    );
    let snap = plain_snapshot(&store.join("store"));
    assert!(snap.contains("a2.py"), "{snap}");
    assert!(!snap.contains("\"file_path\":\"a.py\""), "{text} {snap}");
    assert!(!snap.contains("\"file_path\":\"b.py\""), "{snap}");
    let doc = chisel::json::parse(&snap).unwrap();
    let units = doc.get("code_units").and_then(|v| v.as_array()).unwrap();
    assert_eq!(units.len(), 2, "{snap}");
    let mut fresh = chisel::Engine::open(&dir, Some(&dir.join("fresh"))).unwrap();
    fresh.analyze().unwrap();
    let fresh_snap = chisel::json::parse(&plain_snapshot(&dir.join("fresh/store"))).unwrap();
    let edge_set = |doc: &chisel::json::Value| {
        let mut ids: Vec<String> = doc
            .get("test_edges")
            .and_then(|v| v.as_array())
            .unwrap()
            .iter()
            .map(|e| {
                format!(
                    "{}|{}",
                    e.get("test_id").and_then(|v| v.as_str()).unwrap_or(""),
                    e.get("code_id").and_then(|v| v.as_str()).unwrap_or("")
                )
            })
            .collect();
        ids.sort();
        ids
    };
    assert_eq!(
        edge_set(&doc),
        edge_set(&fresh_snap),
        "update edges\n{snap}"
    );
}

#[test]
fn lock_check_reloads_a_lock_taken_by_another_handle() {
    let dir = scratch("lock-reload");
    fs::write(dir.join("a.py"), "def a():\n    return 1\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut first = chisel::Engine::open(&dir, Some(&store)).unwrap();
    first.analyze().unwrap();
    let mut second = chisel::Engine::open(&dir, Some(&store)).unwrap();
    let args = chisel::json::Value::object(vec![
        (
            "file_path".into(),
            chisel::json::Value::String("a.py".into()),
        ),
        ("agent_id".into(), chisel::json::Value::String("ada".into())),
        ("ttl".into(), chisel::json::Value::Int(60)),
    ]);
    first.dispatch("acquire_file_lock", &args).unwrap();
    let seen = second.dispatch("check_file_lock", &args).unwrap();
    let text = chisel::json::to_string(&seen).unwrap();
    assert!(text.contains("ada"), "{text}");
    let bad = args_with_ttl(0);
    let err = first.dispatch("acquire_file_lock", &bad);
    assert!(err.is_err(), "ttl 0 should fail");
    let err = first.dispatch("acquire_file_lock", &args_with_ttl(-5));
    assert!(err.is_err(), "negative ttl should fail");
}

#[cfg(unix)]
#[test]
fn tool_argument_cannot_run_a_repo_extractor() {
    let dir = scratch("ext-arg");
    fs::create_dir_all(dir.join(".chisel")).unwrap();
    let marker = dir.join("ran.txt");
    let script = dir.join("run.sh");
    let body = format!("#!/bin/sh\ncat >/dev/null\nprintf ran > '{}'\nprintf '%s\\n' '[{{\"name\":\"x\",\"unit_type\":\"function\",\"line_start\":1,\"line_end\":1}}]'\n", marker.display());
    write_exec(&script, &body);
    fs::write(dir.join("a.py"), "def a():\n    return 1\n").unwrap();
    fs::write(
        dir.join(".chisel/extensions.toml"),
        "extractor = \"run.sh\"\n",
    )
    .unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let mut engine = chisel::Engine::open(&dir, Some(&dir.join("store"))).unwrap();
    let args = chisel::json::Value::object(vec![(
        "allow_repo_extractor".into(),
        chisel::json::Value::Bool(true),
    )]);
    let out = engine.dispatch("analyze", &args).unwrap();
    let text = chisel::json::to_string(&out).unwrap();
    assert!(text.contains("repo extractor skipped"), "{text}");
    assert!(!marker.exists());
    let bin = env!("CARGO_BIN_EXE_chisel");
    let allowed = Command::new(bin)
        .args([
            "analyze",
            ".",
            "--allow-repo-extractor",
            "--json",
            "--project-dir",
        ])
        .arg(&dir)
        .arg("--storage-dir")
        .arg(dir.join("allowed"))
        .env("CHISEL_ALLOW_REPO_EXTRACTOR", "0")
        .env_remove("CHISEL_EXTRACTOR")
        .output()
        .unwrap();
    assert!(
        allowed.status.success(),
        "{}",
        String::from_utf8_lossy(&allowed.stderr)
    );
    assert!(marker.exists(), "cli opt-in did not run the extractor");
}

#[cfg(unix)]
#[test]
fn repo_extractor_outside_the_project_is_rejected() {
    let dir = scratch("ext-out");
    fs::create_dir_all(dir.join(".chisel")).unwrap();
    fs::create_dir_all(dir.join("tools")).unwrap();
    let outside = scratch("ext-out-bin");
    let marker = outside.join("ran.txt");
    let script = outside.join("out.sh");
    let body = format!("#!/bin/sh\ncat >/dev/null\nprintf ran > '{}'\nprintf '%s\\n' '[{{\"name\":\"x\",\"unit_type\":\"function\",\"line_start\":1,\"line_end\":1}}]'\n", marker.display());
    write_exec(&script, &body);
    fs::write(dir.join("a.py"), "def a():\n    return 1\n").unwrap();
    fs::write(
        dir.join(".chisel/extensions.toml"),
        format!("extractor = \"{}\"\n", script.display()),
    )
    .unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let bin = env!("CARGO_BIN_EXE_chisel");
    let out = Command::new(bin)
        .args([
            "analyze",
            ".",
            "--allow-repo-extractor",
            "--json",
            "--project-dir",
        ])
        .arg(&dir)
        .arg("--storage-dir")
        .arg(dir.join("store"))
        .env_remove("CHISEL_EXTRACTOR")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("must stay inside the project"), "{text}");
    assert!(!marker.exists());
    std::os::unix::fs::symlink(&script, dir.join("tools/link.sh")).unwrap();
    fs::write(
        dir.join(".chisel/extensions.toml"),
        "extractor = \"tools/link.sh\"\n",
    )
    .unwrap();
    let linked = Command::new(bin)
        .args([
            "analyze",
            ".",
            "--allow-repo-extractor",
            "--json",
            "--project-dir",
        ])
        .arg(&dir)
        .arg("--storage-dir")
        .arg(dir.join("link-store"))
        .env_remove("CHISEL_EXTRACTOR")
        .output()
        .unwrap();
    assert!(
        linked.status.success(),
        "{}",
        String::from_utf8_lossy(&linked.stderr)
    );
    assert!(
        !marker.exists(),
        "symlink extractor ran: {}",
        String::from_utf8_lossy(&linked.stdout)
    );
}

#[test]
fn mcp_binary_name_accepts_an_exe_suffix() {
    assert!(chisel::cli::argv_is_mcp_binary("chisel-mcp"));
    assert!(chisel::cli::argv_is_mcp_binary("chisel-mcp.exe"));
    assert!(chisel::cli::argv_is_mcp_binary("/usr/local/bin/chisel-mcp"));
    assert!(!chisel::cli::argv_is_mcp_binary("chisel"));
    assert!(!chisel::cli::argv_is_mcp_binary("chisel.exe"));
}

#[test]
fn oversized_mcp_body_is_discarded_and_the_next_message_is_read() {
    use std::io::Cursor;
    let header = format!("Content-Length: {}\r\n\r\n", 8 * 1024 * 1024 + 1);
    let mut bytes = header.into_bytes();
    bytes.extend(std::iter::repeat_n(b'x', 8 * 1024 * 1024 + 1));
    let next = b"Content-Length: 2\r\n\r\n{}";
    bytes.extend_from_slice(next);
    let mut input = Cursor::new(bytes);
    let err = chisel::mcp::read_message(&mut input).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    let second = chisel::mcp::read_message(&mut input).unwrap().unwrap();
    assert_eq!(second, "{}");
}

#[test]
fn native_watcher_wakes_when_a_file_appears() {
    let dir = scratch("fswatch");
    fs::create_dir_all(&dir).unwrap();
    let dir2 = dir.clone();
    let handle = std::thread::spawn(move || {
        chisel::fswatch::wait_for_change(&dir2, std::time::Duration::from_secs(3)).unwrap()
    });
    std::thread::sleep(std::time::Duration::from_millis(200));
    fs::write(dir.join("a.py"), "def a():\n    return 1\n").unwrap();
    let woke = handle.join().unwrap();
    assert!(woke, "watcher backend {}", chisel::fswatch::backend_name());
}

#[test]
fn syntax_tree_names_python_and_javascript_units() {
    let py = chisel::syntax::parse(
        "python",
        "class Box:\n    def add(self, n):\n        return n\n\ndef outer():\n    return 1\n",
    )
    .unwrap();
    let names: Vec<_> = py.children.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(names, vec!["Box", "Box.add", "outer"]);
    let js = chisel::syntax::parse(
        "javascript",
        "function add(a) {\n  return a;\n}\nclass Box {\n  m() { return 1; }\n}\n",
    )
    .unwrap();
    let js_names: Vec<_> = js.children.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(js_names, vec!["add", "Box"]);
}

fn args_with_ttl(ttl: i64) -> chisel::json::Value {
    chisel::json::Value::object(vec![
        (
            "file_path".into(),
            chisel::json::Value::String("a.py".into()),
        ),
        ("agent_id".into(), chisel::json::Value::String("ada".into())),
        ("ttl".into(), chisel::json::Value::Int(ttl)),
    ])
}

#[test]
fn stale_generation_returns_status_error_and_retry_keeps_other_writer() {
    let dir = scratch("stale");
    fs::write(dir.join("a.py"), "def a():\n    return 1\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    let mut other = chisel::store::Store::open(&store).unwrap();
    other
        .doc
        .insert("token", chisel::json::Value::String("winner".into()));
    other.save().unwrap();
    let recorded = engine
        .dispatch(
            "record_result",
            &chisel::json::Value::object(vec![
                (
                    "test_id".into(),
                    chisel::json::Value::String("tests/test_a.py:test_a".into()),
                ),
                ("passed".into(), chisel::json::Value::Bool(false)),
            ]),
        )
        .unwrap();
    let text = chisel::json::to_string(&recorded).unwrap();
    assert!(
        text.contains("\"recorded\":true") || text.contains("\"recorded\": true"),
        "{text}"
    );
    let snap = plain_snapshot(&store.join("store"));
    assert!(
        snap.contains("winner"),
        "retry clobbered the other writer: {snap}"
    );
    assert!(snap.contains("tests/test_a.py:test_a"), "{snap}");
    engine.store.fail_stale_remaining = 3;
    let err = engine
        .dispatch(
            "record_result",
            &chisel::json::Value::object(vec![
                (
                    "test_id".into(),
                    chisel::json::Value::String("tests/test_a.py:test_a".into()),
                ),
                ("passed".into(), chisel::json::Value::Bool(false)),
            ]),
        )
        .unwrap();
    let err_text = chisel::json::to_string(&err).unwrap();
    assert!(
        err_text.contains("\"status\":\"error\"") || err_text.contains("\"status\": \"error\""),
        "{err_text}"
    );
    assert!(err_text.contains("stale generation"), "{err_text}");
}

#[test]
fn triage_limit_and_schema_flags_change_results() {
    let dir = scratch("flags");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("src/calc.py"),
        "def add(a, b):\n    return a + b\n\ndef sub(a, b):\n    return a - b\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/extra.py"),
        "from src.calc import add\n\ndef wrapper():\n    return add(1, 1)\n",
    )
    .unwrap();
    fs::write(dir.join("src/fresh.py"), "def fresh():\n    return 1\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    fs::write(dir.join("src/brand_new.py"), "def brand():\n    return 9\n").unwrap();
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    assert_eq!(
        engine.bare_index_builds, 0,
        "no tests means no bare-name index"
    );
    let summary = chisel::json::to_string(&engine.analyze().unwrap()).unwrap();
    assert!(
        summary.contains("test_*.py") && summary.contains("*.spec.ts"),
        "{summary}"
    );
    fs::create_dir_all(dir.join("tests")).unwrap();
    fs::write(dir.join("tests/test_calc.py"), "from src.calc import add, sub\n\ndef test_add():\n    assert add(1, 1) == 2\n\ndef test_sub():\n    assert sub(1, 1) == 0\n").unwrap();
    engine.analyze().unwrap();
    assert_eq!(engine.bare_index_builds, 1, "one index per test file");
    let line = engine
        .dispatch(
            "risk_map",
            &chisel::json::Value::object(vec![
                (
                    "coverage_mode".into(),
                    chisel::json::Value::String("line".into()),
                ),
                (
                    "proximity_adjustment".into(),
                    chisel::json::Value::Bool(true),
                ),
            ]),
        )
        .unwrap();
    let unit = engine
        .dispatch(
            "risk_map",
            &chisel::json::Value::object(vec![
                (
                    "coverage_mode".into(),
                    chisel::json::Value::String("unit".into()),
                ),
                (
                    "proximity_adjustment".into(),
                    chisel::json::Value::Bool(false),
                ),
            ]),
        )
        .unwrap();
    let line_text = chisel::json::to_string(&line).unwrap();
    let unit_text = chisel::json::to_string(&unit).unwrap();
    assert_ne!(
        line_text, unit_text,
        "coverage mode and proximity did not change risk"
    );
    assert!(
        unit_text.contains("\"coverage_gap_mode\":\"unit\"")
            || unit_text.contains("\"coverage_gap_mode\": \"unit\""),
        "{unit_text}"
    );
    let boosted = engine
        .dispatch("risk_map", &chisel::json::Value::object(vec![]))
        .unwrap();
    let plain = engine
        .dispatch(
            "risk_map",
            &chisel::json::Value::object(vec![(
                "exclude_new_file_boost".into(),
                chisel::json::Value::Bool(true),
            )]),
        )
        .unwrap();
    let boosted_text = chisel::json::to_string(&boosted).unwrap();
    let plain_text = chisel::json::to_string(&plain).unwrap();
    assert!(boosted_text.contains("brand_new.py"), "{boosted_text}");
    assert_ne!(
        boosted_text, plain_text,
        "exclude_new_file_boost did not change risk"
    );
    let triage = engine
        .dispatch(
            "triage",
            &chisel::json::Value::object(vec![("limit".into(), chisel::json::Value::Int(1))]),
        )
        .unwrap();
    let triage_text = chisel::json::to_string(&triage).unwrap();
    assert!(
        triage_text.contains("\"truncated\":true") || triage_text.contains("\"truncated\": true"),
        "{triage_text}"
    );
    let files = triage
        .get("top_risk_files")
        .and_then(|v| v.as_array())
        .unwrap();
    assert_eq!(files.len(), 1, "{triage_text}");
}

#[test]
fn second_process_sees_job_progress_and_cancel() {
    let dir = scratch("jobproc");
    fs::create_dir_all(dir.join("src")).unwrap();
    for i in 0..8 {
        fs::write(dir.join(format!("src/f{i}.py")), "def f():\n    return 1\n").unwrap();
    }
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let _pace = JobPaceGuard::set("250");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    let job = engine.start_job("analyze").unwrap();
    let id = job
        .get("job_id")
        .and_then(|v| v.as_str())
        .unwrap()
        .to_string();
    let bin = env!("CARGO_BIN_EXE_chisel");
    let mut saw_progress = false;
    let mut last_progress = String::new();
    let progress_deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < progress_deadline {
        std::thread::sleep(Duration::from_millis(50));
        let out = Command::new(bin)
            .args(["job-status", &id, "--project-dir"])
            .arg(&dir)
            .arg("--storage-dir")
            .arg(&store)
            .arg("--json")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        last_progress = text.clone();
        if text.contains("progress_pct")
            && !text.contains("\"progress_pct\":0")
            && !text.contains("\"progress_pct\": 0")
        {
            saw_progress = true;
            break;
        }
    }
    assert!(
        saw_progress,
        "second process did not observe progress: {last_progress}"
    );
    let cancel = Command::new(bin)
        .args(["cancel-job", &id, "--project-dir"])
        .arg(&dir)
        .arg("--storage-dir")
        .arg(&store)
        .arg("--json")
        .output()
        .unwrap();
    assert!(
        cancel.status.success(),
        "{}",
        String::from_utf8_lossy(&cancel.stderr)
    );
    let mut saw_cancel = false;
    let mut last_status = String::new();
    let cancel_deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < cancel_deadline {
        std::thread::sleep(Duration::from_millis(50));
        let out = Command::new(bin)
            .args(["job-status", &id, "--project-dir"])
            .arg(&dir)
            .arg("--storage-dir")
            .arg(&store)
            .arg("--json")
            .output()
            .unwrap();
        last_status = format!(
            "stdout={} stderr={} code={:?}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
            out.status.code()
        );
        if last_status.contains("\"status\":\"cancelled\"")
            || last_status.contains("\"status\": \"cancelled\"")
            || last_status.contains("cancel_requested")
        {
            saw_cancel = true;
            break;
        }
    }
    // Wait briefly for the background worker to observe the cancel file before dropping _pace.
    let settle_deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < settle_deadline {
        let st = engine.job_status_value(&id);
        if matches!(
            st.get("status").and_then(|v| v.as_str()),
            Some("cancelled" | "completed" | "failed")
        ) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(_pace);
    assert!(
        saw_cancel,
        "second process did not observe cancel: {last_status}"
    );
}

fn shard_pair(dir: &Path) -> chisel::Engine {
    init_repo(dir);
    commit_all(dir, "init");
    let mut engine = chisel::Engine::open(dir, Some(&dir.join("store"))).unwrap();
    engine.set_shards(vec![
        ("frontend".into(), "frontend".into()),
        ("backend".into(), "backend".into()),
    ]);
    engine
}

fn impact_ids(engine: &mut chisel::Engine, file: &str) -> Vec<String> {
    let args = chisel::json::Value::object(vec![(
        "files".into(),
        chisel::json::Value::Array(vec![chisel::json::Value::String(file.into())]),
    )]);
    let result = engine.dispatch("impact", &args).unwrap();
    result
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| {
            row.get("test_id")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
        .collect()
}

#[test]
fn cross_shard_direct_edge_is_replaced_not_stacked() {
    let dir = scratch("cross-direct");
    fs::create_dir_all(dir.join("frontend")).unwrap();
    fs::create_dir_all(dir.join("backend")).unwrap();
    fs::write(
        dir.join("backend/b.py"),
        "def b():\n    return 1\n\ndef keep():\n    return 2\n",
    )
    .unwrap();
    fs::write(
        dir.join("frontend/test_b.py"),
        "from backend.b import b\n\ndef test_b():\n    assert b() == 1\n",
    )
    .unwrap();
    let mut engine = shard_pair(&dir);
    engine.analyze().unwrap();
    let ids = impact_ids(&mut engine, "backend/b.py");
    assert!(
        ids.iter().any(|id| id == "frontend/test_b.py:test_b"),
        "{ids:?}"
    );
    let parent = plain_snapshot(&dir.join("store/store"));
    let doc = chisel::json::parse(&parent).unwrap();
    let count = doc
        .get("test_edges")
        .and_then(|v| v.as_array())
        .unwrap()
        .len();
    assert!(count >= 1, "{parent}");
    engine.analyze().unwrap();
    let again = chisel::json::parse(&plain_snapshot(&dir.join("store/store"))).unwrap();
    assert_eq!(
        again
            .get("test_edges")
            .and_then(|v| v.as_array())
            .unwrap()
            .len(),
        count,
        "second analyze stacked cross edges"
    );
    let stats = engine.stats().unwrap();
    assert_eq!(
        stats.get("cross_shard_test_edges").and_then(|v| v.as_i64()),
        Some(count as i64)
    );
    engine
        .record_result("frontend/test_b.py:test_b", false)
        .unwrap();
    let suggested = engine.suggest_tests("backend/b.py").unwrap();
    let row = suggested
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r.get("test_id").and_then(|v| v.as_str()) == Some("frontend/test_b.py:test_b"))
        .unwrap();
    assert!(
        (row.get("failure_rate").and_then(|v| v.as_f64()).unwrap() - 1.0).abs() < 1e-9,
        "{row:?}"
    );
    let mut backend = chisel::store::Store::open(&dir.join("store/shards/backend")).unwrap();
    let kept: Vec<chisel::json::Value> = backend
        .array("code_units")
        .into_iter()
        .filter(|u| u.get("name").and_then(|v| v.as_str()) != Some("b"))
        .collect();
    backend
        .doc
        .insert("code_units", chisel::json::Value::Array(kept));
    backend.save().unwrap();
    let stale = engine.stale_tests().unwrap();
    let text = chisel::json::to_string(&stale).unwrap();
    assert!(text.contains("frontend/test_b.py:test_b"), "{text}");
    assert!(text.contains("backend/b.py:b:function"), "{text}");
}

#[test]
fn cross_shard_import_walk_reaches_the_covering_test() {
    let dir = scratch("cross-walk");
    fs::create_dir_all(dir.join("frontend")).unwrap();
    fs::create_dir_all(dir.join("backend")).unwrap();
    fs::write(dir.join("backend/b.py"), "def b():\n    return 1\n").unwrap();
    fs::write(
        dir.join("frontend/a.py"),
        "from backend.b import b\n\ndef a():\n    return b()\n",
    )
    .unwrap();
    fs::write(
        dir.join("frontend/test_a.py"),
        "from frontend.a import a\n\ndef test_a():\n    assert a() == 1\n",
    )
    .unwrap();
    let mut engine = shard_pair(&dir);
    engine.analyze().unwrap();
    let ids = impact_ids(&mut engine, "backend/b.py");
    assert!(
        ids.iter().any(|id| id == "frontend/test_a.py:test_a"),
        "{ids:?}"
    );
}

fn chisel_at(dir: &Path, store: &Path, args: &[&str], now: &str) -> String {
    let bin = env!("CARGO_BIN_EXE_chisel");
    let out = Command::new(bin)
        .args(args)
        .arg("--json")
        .arg("--project-dir")
        .arg(dir)
        .arg("--storage-dir")
        .arg(store)
        .env("CHISEL_NOW", now)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn flakiness_trend_uses_week_buckets_and_pytest_ids_join() {
    let dir = scratch("flake");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("tests")).unwrap();
    fs::write(
        dir.join("src/calc.py"),
        "def add(a, b):\n    return a + b\n",
    )
    .unwrap();
    fs::write(dir.join("tests/test_calc.py"), "from src.calc import add\n\ndef test_add():\n    assert add(1, 1) == 2\n\ndef test_sub():\n    assert add(2, 1) == 1\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let now = 1_700_000_000i64;
    let day = 86400i64;
    chisel_at(&dir, &store, &["analyze", "."], &now.to_string());
    chisel_at(
        &dir,
        &store,
        &["record-result", "tests/test_calc.py:test_add", "FAILED"],
        &(now - 21 * day).to_string(),
    );
    chisel_at(
        &dir,
        &store,
        &["record-result", "tests/test_calc.py:test_add", "PASSED"],
        &now.to_string(),
    );
    chisel_at(
        &dir,
        &store,
        &["record-result", "tests/test_calc.py:test_sub", "PASSED"],
        &(now - 21 * day).to_string(),
    );
    chisel_at(
        &dir,
        &store,
        &["record-result", "tests/test_calc.py:test_sub", "FAILED"],
        &(now - day).to_string(),
    );
    let suggested = chisel_at(
        &dir,
        &store,
        &["suggest-tests", "src/calc.py"],
        &now.to_string(),
    );
    let doc = chisel::json::parse(&suggested).unwrap();
    let add = doc
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r.get("test_id").and_then(|v| v.as_str()) == Some("tests/test_calc.py:test_add"))
        .unwrap();
    let sub = doc
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r.get("test_id").and_then(|v| v.as_str()) == Some("tests/test_calc.py:test_sub"))
        .unwrap();
    assert!(
        add.get("flakiness_trend").and_then(|v| v.as_f64()).unwrap() < 0.0,
        "{add:?}"
    );
    assert!(
        sub.get("flakiness_trend").and_then(|v| v.as_f64()).unwrap() > 0.0,
        "{sub:?}"
    );
    let risk = chisel_at(&dir, &store, &["risk-map"], &now.to_string());
    let risk_doc = chisel::json::parse(&risk).unwrap();
    let file = risk_doc
        .get("files")
        .and_then(|v| v.as_array())
        .unwrap()
        .iter()
        .find(|r| r.get("file_path").and_then(|v| v.as_str()) == Some("src/calc.py"))
        .unwrap();
    assert!(file.get("flakiness_trend").is_some(), "{file:?}");
    let planted = {
        let mut snap = chisel::store::Store::open(&store).unwrap();
        snap.array_mut("test_results")
            .push(chisel::json::Value::object(vec![
                (
                    "test_id".into(),
                    chisel::json::Value::String("tests/test_calc.py:test_add".into()),
                ),
                ("passed".into(), chisel::json::Value::Bool(false)),
            ]));
        snap.save().unwrap();
        chisel_at(
            &dir,
            &store,
            &["suggest-tests", "src/calc.py"],
            &now.to_string(),
        )
    };
    let planted_doc = chisel::json::parse(&planted).unwrap();
    let add_again = planted_doc
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r.get("test_id").and_then(|v| v.as_str()) == Some("tests/test_calc.py:test_add"))
        .unwrap();
    assert!(
        add_again
            .get("failure_rate")
            .and_then(|v| v.as_f64())
            .unwrap()
            > 0.0,
        "{add_again:?}"
    );
    #[cfg(unix)]
    {
        let pytest = dir.join("pytest");
        fs::write(
            &pytest,
            "#!/bin/sh\necho 'tests/test_calc.py::test_add FAILED'\nexit 1\n",
        )
        .unwrap();
        let _ = Command::new("chmod").arg("+x").arg(&pytest).status();
        let bin = env!("CARGO_BIN_EXE_chisel");
        let run = Command::new(bin)
            .args(["run", "--project-dir"])
            .arg(&dir)
            .arg("--storage-dir")
            .arg(&store)
            .arg("--")
            .arg(&pytest)
            .env("CHISEL_NOW", now.to_string())
            .current_dir(&dir)
            .output()
            .unwrap();
        assert_eq!(
            run.status.code(),
            Some(1),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        let snap = plain_snapshot(&store.join("store"));
        assert!(snap.contains("tests/test_calc.py:test_add"), "{snap}");
        assert!(!snap.contains("tests/test_calc.py::test_add"), "{snap}");
        let after = chisel_at(
            &dir,
            &store,
            &["suggest-tests", "src/calc.py"],
            &now.to_string(),
        );
        let after_doc = chisel::json::parse(&after).unwrap();
        let joined = after_doc
            .as_array()
            .unwrap()
            .iter()
            .find(|r| {
                r.get("test_id").and_then(|v| v.as_str()) == Some("tests/test_calc.py:test_add")
            })
            .unwrap();
        assert!(
            joined.get("failure_rate").and_then(|v| v.as_f64()).unwrap() > 0.0,
            "{joined:?}"
        );
    }
}

#[test]
fn undated_result_sets_failure_rate_without_a_trend() {
    let dir = scratch("undated");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("tests")).unwrap();
    fs::write(
        dir.join("src/calc.py"),
        "def add(a, b):\n    return a + b\n",
    )
    .unwrap();
    fs::write(
        dir.join("tests/test_calc.py"),
        "from src.calc import add\n\ndef test_add():\n    assert add(1, 1) == 2\n",
    )
    .unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    engine
        .store
        .array_mut("test_results")
        .push(chisel::json::Value::object(vec![
            (
                "test_id".into(),
                chisel::json::Value::String("tests/test_calc.py:test_add".into()),
            ),
            ("passed".into(), chisel::json::Value::Bool(false)),
        ]));
    engine.store.save().unwrap();
    let suggested = engine.suggest_tests("src/calc.py").unwrap();
    let row = suggested
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r.get("test_id").and_then(|v| v.as_str()) == Some("tests/test_calc.py:test_add"))
        .unwrap();
    assert!(
        (row.get("failure_rate").and_then(|v| v.as_f64()).unwrap() - 1.0).abs() < 1e-9,
        "{row:?}"
    );
    assert!(row.get("flakiness_trend").is_none(), "{row:?}");
    let risk = engine.risk_map().unwrap();
    let text = chisel::json::to_string(&risk).unwrap();
    assert!(!text.contains("flakiness_trend"), "{text}");
}

#[test]
fn files_outside_shard_prefixes_are_analyzed() {
    let dir = scratch("unassigned");
    fs::create_dir_all(dir.join("frontend")).unwrap();
    fs::create_dir_all(dir.join("backend")).unwrap();
    fs::write(dir.join("root.py"), "def root():\n    return 1\n").unwrap();
    fs::write(
        dir.join("frontend/test_root.py"),
        "from root import root\n\ndef test_root():\n    assert root() == 1\n",
    )
    .unwrap();
    fs::write(dir.join("backend/b.py"), "def b():\n    return 2\n").unwrap();
    let mut engine = shard_pair(&dir);
    engine.analyze().unwrap();
    let snap = plain_snapshot(&dir.join("store/shards/_unassigned/store"));
    assert!(snap.contains("root.py"), "{snap}");
    let stats = engine.stats().unwrap();
    assert!(
        stats
            .get("code_units")
            .and_then(|v| v.as_i64())
            .unwrap_or(0)
            >= 3,
        "{stats:?}"
    );
    let ids = impact_ids(&mut engine, "root.py");
    assert!(
        ids.iter().any(|id| id == "frontend/test_root.py:test_root"),
        "{ids:?}"
    );
    let risk = engine.risk_map().unwrap();
    let text = chisel::json::to_string(&risk).unwrap();
    assert!(text.contains("root.py"), "{text}");
}

#[test]
fn working_tree_stale_sees_a_deleted_name_before_update() {
    let dir = scratch("wt-stale");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("tests")).unwrap();
    fs::write(
        dir.join("src/calc.py"),
        "def add(a, b):\n    return a + b\n\ndef sub(a, b):\n    return a - b\n",
    )
    .unwrap();
    fs::write(
        dir.join("tests/test_calc.py"),
        "from src.calc import add, sub\n\ndef test_sub():\n    assert sub(2, 1) == 1\n",
    )
    .unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let mut engine = chisel::Engine::open(&dir, Some(&dir.join("store"))).unwrap();
    engine.analyze().unwrap();
    fs::write(
        dir.join("src/calc.py"),
        "def add(a, b):\n    return a + b\n",
    )
    .unwrap();
    let before = engine.stale_tests().unwrap();
    let before_text = chisel::json::to_string(&before).unwrap();
    assert!(!before_text.contains("working_tree"), "{before_text}");
    engine.working_tree = true;
    let after = engine.stale_tests().unwrap();
    let text = chisel::json::to_string(&after).unwrap();
    assert!(text.contains("working_tree"), "{text}");
    assert!(text.contains("src/calc.py:sub:function"), "{text}");
}

#[test]
fn watch_polls_git_status_and_updates() {
    use std::io::Read;
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::Instant;
    let dir = scratch("watch");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/a.py"), "def a():\n    return 1\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let bin = env!("CARGO_BIN_EXE_chisel");
    let analyzed = Command::new(bin)
        .args(["analyze", ".", "--json", "--project-dir"])
        .arg(&dir)
        .arg("--storage-dir")
        .arg(&store)
        .output()
        .unwrap();
    assert!(
        analyzed.status.success(),
        "{}",
        String::from_utf8_lossy(&analyzed.stderr)
    );
    let mut child = Command::new(bin)
        .args(["watch", "--interval", "1", "--json", "--project-dir"])
        .arg(&dir)
        .arg("--storage-dir")
        .arg(&store)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut acc = String::new();
        let mut tmp = [0u8; 256];
        loop {
            match stdout.read(&mut tmp) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    acc.push_str(&String::from_utf8_lossy(&tmp[..n]));
                    if tx.send(acc.clone()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let mut latest = String::new();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        if let Ok(text) = rx.recv_timeout(Duration::from_millis(200)) {
            latest = text;
            if latest.contains("watching") {
                break;
            }
        }
    }
    assert!(latest.contains("watching"), "{latest}");
    fs::write(dir.join("src/a.py"), "def a():\n    return 2\n").unwrap();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(8) {
        if let Ok(text) = rx.recv_timeout(Duration::from_millis(200)) {
            latest = text;
        }
        if latest.contains("files_updated") {
            break;
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    assert!(
        latest.contains("\"files_updated\": 1") || latest.contains("\"files_updated\":1"),
        "{latest}"
    );
}

#[test]
fn watch_keeps_running_after_a_git_index_lock() {
    use std::io::Read;
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::Instant;
    let dir = scratch("watch-lock");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/a.py"), "def a():\n    return 1\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let bin = env!("CARGO_BIN_EXE_chisel");
    let analyzed = Command::new(bin)
        .args(["analyze", ".", "--json", "--project-dir"])
        .arg(&dir)
        .arg("--storage-dir")
        .arg(&store)
        .output()
        .unwrap();
    assert!(
        analyzed.status.success(),
        "{}",
        String::from_utf8_lossy(&analyzed.stderr)
    );
    let mut child = Command::new(bin)
        .args(["watch", "--interval", "1", "--json", "--project-dir"])
        .arg(&dir)
        .arg("--storage-dir")
        .arg(&store)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut acc = String::new();
        let mut tmp = [0u8; 256];
        loop {
            match stdout.read(&mut tmp) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    acc.push_str(&String::from_utf8_lossy(&tmp[..n]));
                    if tx.send(acc.clone()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let mut latest = String::new();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        if let Ok(text) = rx.recv_timeout(Duration::from_millis(200)) {
            latest = text;
            if latest.contains("watching") {
                break;
            }
        }
    }
    fs::write(dir.join(".git/index.lock"), "busy").unwrap();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(4) {
        if let Ok(text) = rx.recv_timeout(Duration::from_millis(200)) {
            latest = text;
        }
        if latest.contains("\"status\": \"error\"") || latest.contains("\"status\":\"error\"") {
            break;
        }
    }
    assert!(
        child.try_wait().unwrap().is_none(),
        "watch exited on the index lock: {latest}"
    );
    fs::remove_file(dir.join(".git/index.lock")).unwrap();
    fs::write(dir.join("src/a.py"), "def a():\n    return 3\n").unwrap();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(8) {
        if let Ok(text) = rx.recv_timeout(Duration::from_millis(200)) {
            latest = text;
        }
        if latest.contains("files_updated") {
            break;
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    assert!(
        latest.contains("\"files_updated\": 1") || latest.contains("\"files_updated\":1"),
        "{latest}"
    );
}

#[test]
fn lock_refusals_and_unknown_tools_say_what_to_do() {
    let dir = scratch("lockmsg");
    fs::write(dir.join("a.py"), "def f():\n    return 1\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    let call = |engine: &mut chisel::Engine, name: &str, pairs: &[(&str, &str)]| {
        let args = chisel::json::Value::object(
            pairs
                .iter()
                .map(|(k, v)| {
                    (
                        k.to_string().into(),
                        chisel::json::Value::String(v.to_string()),
                    )
                })
                .collect(),
        );
        engine.dispatch(name, &args)
    };
    call(
        &mut engine,
        "acquire_file_lock",
        &[
            ("file_path", "a.py"),
            ("agent_id", "planner"),
            ("purpose", "step 2 of 3: rename f"),
        ],
    )
    .unwrap();
    let refused = call(
        &mut engine,
        "acquire_file_lock",
        &[("file_path", "a.py"), ("agent_id", "coder")],
    )
    .unwrap();
    assert_eq!(
        refused.get("acquired").and_then(|v| v.as_bool()),
        Some(false)
    );
    assert_eq!(
        refused.get("holder").and_then(|v| v.as_str()),
        Some("planner")
    );
    assert_eq!(
        refused.get("purpose").and_then(|v| v.as_str()),
        Some("step 2 of 3: rename f")
    );
    assert!(
        refused
            .get("ttl_remaining")
            .and_then(|v| v.as_f64())
            .unwrap()
            > 0.0
    );
    assert!(refused
        .get("reason")
        .and_then(|v| v.as_str())
        .unwrap()
        .contains("planner holds this lock"));

    let wrong = call(
        &mut engine,
        "release_file_lock",
        &[("file_path", "a.py"), ("agent_id", "coder")],
    )
    .unwrap();
    assert_eq!(wrong.get("released").and_then(|v| v.as_bool()), Some(false));
    assert_eq!(
        wrong.get("holder").and_then(|v| v.as_str()),
        Some("planner")
    );
    assert!(wrong
        .get("reason")
        .and_then(|v| v.as_str())
        .unwrap()
        .contains("Only the holder"));
    let none = call(
        &mut engine,
        "refresh_file_lock",
        &[("file_path", "b.py"), ("agent_id", "coder")],
    )
    .unwrap();
    assert_eq!(none.get("refreshed").and_then(|v| v.as_bool()), Some(false));
    assert!(none
        .get("reason")
        .and_then(|v| v.as_str())
        .unwrap()
        .contains("No active lock on b.py"));

    let err = call(&mut engine, "suggest_test", &[]).unwrap_err();
    assert!(
        err.starts_with("unknown tool: suggest_test. Valid tools: analyze, impact, suggest_tests"),
        "{err}"
    );
}

#[test]
fn risk_rows_are_compact_and_skip_test_support_code() {
    let dir = scratch("riskrows");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("tests/fixtures/sample/src")).unwrap();
    fs::write(dir.join("src/app.py"), "def run():\n    return 1\n").unwrap();
    fs::write(
        dir.join("tests/fixtures/sample/src/hub.py"),
        "def hub():\n    return 2\n",
    )
    .unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    let risk = engine
        .dispatch("risk_map", &chisel::json::Value::object(vec![]))
        .unwrap();
    let files = risk.get("files").and_then(|v| v.as_array()).unwrap();
    let paths: Vec<&str> = files
        .iter()
        .filter_map(|f| f.get("file_path").and_then(|v| v.as_str()))
        .collect();
    assert_eq!(
        paths,
        vec!["src/app.py"],
        "fixture code under tests/ must not be ranked"
    );
    let row = chisel::json::to_string(&files[0]).unwrap();
    for noise in [
        "\"unit_name\"",
        "shadow_edge_count",
        "dynamic_edge_count",
        "\"cochange_branch\"",
        ":0.0,",
        ":0.0}",
        ":0,",
        ":0}",
        ":null",
        ":[]",
    ] {
        assert!(!row.contains(noise), "{noise} in {row}");
    }
    assert!(
        row.contains("\"risk_score\"") && row.contains("\"coverage_gap\":1.0"),
        "{row}"
    );
    let gaps = engine
        .dispatch("test_gaps", &chisel::json::Value::object(vec![]))
        .unwrap();
    assert!(!chisel::json::to_string(&gaps).unwrap().contains("hub.py"));
    let all = engine
        .dispatch(
            "risk_map",
            &chisel::json::Value::object(vec![(
                "exclude_tests".into(),
                chisel::json::Value::Bool(false),
            )]),
        )
        .unwrap();
    assert!(chisel::json::to_string(&all)
        .unwrap()
        .contains("tests/fixtures/sample/src/hub.py"));
}

fn snapshot_rows(store: &Path, key: &str) -> Vec<String> {
    // Through the store: some tables are compact on disk.
    let snap = chisel::store::Store::open(store).unwrap();
    let mut rows: Vec<String> = snap
        .rows(key)
        .iter()
        .map(|r| chisel::json::to_string(r).unwrap())
        .collect();
    assert!(!rows.is_empty(), "no {key} rows");
    rows.sort();
    rows
}

/// The history stream must store exactly what one `git log -L` per function and one
/// `git blame` per file stored, on a history with a rename, a merge, and a dirty file.
#[test]
fn history_stream_matches_per_function_git_and_spawns_neither() {
    let dir = scratch("stream");
    fs::create_dir_all(dir.join("src")).unwrap();
    init_repo(&dir);
    let step = |files: &[(&str, &str)], msg: &str| {
        for (p, t) in files {
            fs::write(dir.join(p), t).unwrap();
        }
        commit_all(&dir, msg);
    };
    step(
        &[(
            "src/a.py",
            "def alpha(x):\n    return x\n\n\ndef beta(y):\n    return y\n",
        )],
        "one",
    );
    step(
        &[
            (
                "src/a.py",
                "def alpha(x):\n    x = abs(x)\n    return x\n\n\ndef beta(y):\n    return y\n",
            ),
            ("src/c.py", "def gamma():\n    return 3\n"),
        ],
        "two",
    );
    git(&dir, &["mv", "src/a.py", "src/b.py"]);
    commit_all(&dir, "rename");
    git(&dir, &["checkout", "-q", "-b", "side"]);
    step(
        &[(
            "src/b.py",
            "def alpha(x):\n    x = abs(x)\n    return x\n\n\ndef beta(y):\n    return y + 1\n",
        )],
        "side",
    );
    git(&dir, &["checkout", "-q", "main"]);
    step(&[("src/c.py", "def gamma():\n    return 4\n")], "main");
    git(&dir, &["merge", "-q", "--no-edit", "side"]);
    fs::write(dir.join("src/c.py"), "def gamma():\n    return 5\n").unwrap();

    let slow_store = dir.join("slow");
    let mut slow = chisel::Engine::open(&dir, Some(&slow_store)).unwrap();
    slow.history_stream = false;
    slow.analyze().unwrap();

    let fast_store = dir.join("fast");
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut fast = chisel::Engine::open(&dir, Some(&fast_store)).unwrap();
    fast.set_git_runner(recording_runner(Arc::clone(&log)));
    fast.analyze().unwrap();

    for key in ["churn", "blame"] {
        assert_eq!(
            snapshot_rows(&fast_store, key),
            snapshot_rows(&slow_store, key),
            "{key} differs"
        );
    }
    assert!(
        snapshot_rows(&fast_store, "churn")
            .iter()
            .any(|r| r.contains("\"unit_name\":\"beta\"")),
        "no unit churn"
    );
    let spawns = log.lock().unwrap().clone();
    let per_function: Vec<&String> = spawns.iter().filter(|s| s.contains("-L:")).collect();
    let blames: Vec<&String> = spawns.iter().filter(|s| s.contains("blame")).collect();
    // Only the dirty file needs real `git blame` (uncommitted lines); nothing needs `-L`.
    assert!(per_function.is_empty(), "{per_function:?}");
    assert_eq!(blames.len(), 1, "{blames:?}");
    assert!(blames[0].contains("src/c.py"), "{blames:?}");
}

#[test]
fn update_lists_files_and_reads_new_commits_together() {
    let dir = scratch("updpar");
    fs::write(dir.join("a.py"), "def a():\n    return 1\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    fs::write(dir.join("a.py"), "def a():\n    return 2\n").unwrap();
    commit_all(&dir, "two");
    let inflight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let (now, max) = (Arc::clone(&inflight), Arc::clone(&peak));
    engine.set_git_runner(Arc::new(move |repo, args| {
        let tracked = args.contains(&"ls-files")
            || (args.first() == Some(&"log") && args.iter().any(|a| a.contains("..")));
        if tracked {
            max.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(40));
        }
        let out = Command::new("git").args(args).current_dir(repo).output();
        if tracked {
            now.fetch_sub(1, Ordering::SeqCst);
        }
        out
    }));
    let update = engine.update().unwrap();
    assert_eq!(
        update.get("new_commits").and_then(|v| v.as_i64()),
        Some(1),
        "{update:?}"
    );
    assert_eq!(
        peak.load(Ordering::SeqCst),
        2,
        "file listing and git log ran one after the other"
    );
}
