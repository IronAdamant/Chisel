//! Round 3 (a field report from Mem-Harness on a large Rust workspace): an empty snapshot never
//! answers like a real one and is analysed on first use; hints name only switched-on tools, as
//! the agent sees them; jobs block until done and report once; `chisel ready`; read-only
//! annotations; results carry evidence and open issues; `diff_impact` says which reached tests
//! have no result on this tree; worktree overlays with a function added and one deleted.

use chisel::json::{self, Value};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

fn scratch(name: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let p = std::env::temp_dir().join(format!(
        "chisel-r3-{name}-{t}-{}",
        N.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&p).unwrap();
    p
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_DATE", "2024-03-01T00:00:00+00:00")
        .env("GIT_COMMITTER_DATE", "2024-03-01T00:00:00+00:00")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

const CARGO: &str = "[package]\nname = \"sample\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
const LIB: &str = "pub mod geom;\npub mod shapes;\n";
const GEOM: &str = "pub fn yaw(x: f32) -> f32 {\n    x * 2.0\n}\n\npub fn aligned(x: f32) -> bool {\n    yaw(x) > 1.0\n}\n";
const SHAPES: &str = "pub fn area(w: f32, h: f32) -> f32 {\n    w * h\n}\n\npub fn perimeter(w: f32, h: f32) -> f32 {\n    2.0 * (w + h)\n}\n";
const TESTS: &str = "use sample::geom::{aligned, yaw};\nuse sample::shapes::{area, perimeter};\n\n#[test]\nfn yaw_doubles() {\n    assert_eq!(yaw(1.0), 2.0);\n}\n\n#[test]\nfn aligned_past_one() {\n    assert!(aligned(1.0));\n}\n\n#[test]\nfn area_multiplies() {\n    assert_eq!(area(2.0, 3.0), 6.0);\n}\n\n#[test]\nfn perimeter_adds() {\n    assert_eq!(perimeter(2.0, 3.0), 10.0);\n}\n";

/// A one-crate repository on `main`, committed and never analysed.
fn repo() -> PathBuf {
    let dir = scratch("repo");
    for (p, t) in [
        ("Cargo.toml", CARGO),
        ("src/lib.rs", LIB),
        ("src/geom.rs", GEOM),
        ("src/shapes.rs", SHAPES),
        ("tests/t.rs", TESTS),
        (".gitignore", ".chisel/\n"),
    ] {
        let path = dir.join(p);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, t).unwrap();
    }
    git(&dir, &["init", "-q", "-b", "main"]);
    for (k, v) in [
        ("user.email", "a@example.com"),
        ("user.name", "Ann"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
    ] {
        git(&dir, &["config", k, v]);
    }
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    dir
}

fn edit(path: &Path, from: &str, to: &str) {
    let text = fs::read_to_string(path).unwrap();
    assert!(text.contains(from), "{from} not in {}", path.display());
    fs::write(path, text.replacen(from, to, 1)).unwrap();
}

/// The CLI in `dir`, with only the given variables of ours set.
fn cli(dir: &Path, args: &[&str], vars: &[(&str, &str)]) -> (i32, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_chisel"));
    cmd.args(args).current_dir(dir);
    for k in [
        "CHISEL_PROJECT_DIR",
        "CHISEL_STORAGE_DIR",
        "CHISEL_TOOLS",
        "CHISEL_DISABLE",
        "CHISEL_MCP_WAIT_SECS",
        "CHISEL_JOB_PACE_MS",
        "MEM_HARNESS",
        "MEM_HARNESS_TOOL_PREFIX",
        "CHISEL_JOB_TIME_LIMIT_SECS",
    ] {
        cmd.env_remove(k);
    }
    for (k, v) in vars {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn json_of(text: &str) -> Value {
    json::parse(text.trim()).unwrap_or_else(|e| panic!("{e:?}: {text}"))
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(|x| x.as_str()).unwrap_or("")
}

/// A stdio MCP server started in `dir` (as Mem-Harness starts it), kept for several calls.
struct Server {
    child: Child,
    stdin: ChildStdin,
    out: BufReader<ChildStdout>,
    next: i64,
}

impl Server {
    fn start(dir: &Path, vars: &[(&str, &str)]) -> Server {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_chisel"));
        cmd.arg("serve-mcp").current_dir(dir);
        for k in [
            "CHISEL_PROJECT_DIR",
            "CHISEL_STORAGE_DIR",
            "CHISEL_TOOLS",
            "CHISEL_DISABLE",
            "CHISEL_MCP_WAIT_SECS",
            "CHISEL_JOB_PACE_MS",
            "MEM_HARNESS",
            "MEM_HARNESS_TOOL_PREFIX",
            "CHISEL_JOB_TIME_LIMIT_SECS",
        ] {
            cmd.env_remove(k);
        }
        for (k, v) in vars {
            cmd.env(k, v);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        Server {
            child,
            stdin,
            out,
            next: 1,
        }
    }

    fn request(&mut self, method: &str, params: &str) -> Value {
        let id = self.next;
        self.next += 1;
        writeln!(
            self.stdin,
            r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{params}}}"#
        )
        .unwrap();
        self.stdin.flush().unwrap();
        loop {
            let mut line = String::new();
            assert!(self.out.read_line(&mut line).unwrap() > 0, "server closed");
            let msg = json_of(&line);
            if msg.get("id").and_then(|v| v.as_i64()) == Some(id) {
                return msg.get("result").cloned().unwrap_or(msg);
            }
        }
    }

    /// `tools/call`: (the reply's `result`, its `next_steps`, `isError`).
    fn call(&mut self, name: &str, args: &str) -> (Value, Vec<Value>, bool) {
        let reply = self.request(
            "tools/call",
            &format!(r#"{{"name":"{name}","arguments":{args}}}"#),
        );
        let is_error = reply
            .get("isError")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let text = reply
            .get("content")
            .and_then(|c| c.as_array())
            .and_then(|a| a.first())
            .map(|c| s(c, "text").to_string())
            .unwrap_or_default();
        let body = json_of(&text);
        let result = body.get("result").cloned().unwrap_or(body.clone());
        let steps = body
            .get("next_steps")
            .and_then(|v| v.as_array())
            .map(|a| a.to_vec())
            .unwrap_or_default();
        (result, steps, is_error)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Every string in a value, with the key that holds it.
fn strings(v: &Value, key: &str, out: &mut Vec<(String, String)>) {
    match v {
        Value::Object(pairs) => pairs.iter().for_each(|(k, x)| strings(x, k, out)),
        Value::Array(items) => items.iter().for_each(|x| strings(x, key, out)),
        other => {
            if let Some(text) = other.as_str() {
                out.push((key.to_string(), text.to_string()));
            }
        }
    }
}

fn mentions(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + word.len()..].chars().next();
        !before.is_some_and(|c| c.is_alphanumeric() || c == '_')
            && !after.is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

#[test]
fn a_read_tool_on_a_project_never_analysed_analyses_it_first() {
    let dir = repo();
    let store = scratch("store");
    let store_arg = store.to_string_lossy().to_string();
    edit(&dir.join("src/geom.rs"), "x * 2.0", "x + x");
    let mut server = Server::start(&dir, &[("CHISEL_STORAGE_DIR", &store_arg)]);
    let (result, _, is_error) = server.call("diff_impact", "{}");
    assert!(!is_error, "{result:?}");
    assert!(
        s(&result, "analyzed_first").starts_with(
            "Chisel had no snapshot of this project, so this call analysed it first (4 code files"
        ),
        "{result:?}"
    );
    let ids: Vec<&str> = result
        .get("items")
        .and_then(|v| v.as_array())
        .unwrap()
        .iter()
        .map(|r| s(r, "test_id"))
        .collect();
    assert!(
        ids.contains(&"tests/t.rs:yaw_doubles"),
        "a real answer, not an empty one: {result:?}"
    );
    // Said once: the next call answers from the snapshot.
    let (stats, _, _) = server.call("stats", "{}");
    assert!(
        stats.get("analyzed_first").is_none()
            && stats
                .get("code_units")
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                > 0,
        "{stats:?}"
    );
    assert!(
        !dir.join(".chisel").exists(),
        "the snapshot is where CHISEL_STORAGE_DIR says"
    );
    drop(server);

    // The CLI analyses inline on first use as well.
    let dir = repo();
    let (code, out, err) = cli(&dir, &["--json", "test-gaps"], &[]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("\"analyzed_first\""), "{out}");
}

#[test]
fn a_first_analysis_still_running_returns_non_error_indexing_and_job_status_waits_for_it() {
    let dir = repo();
    let store = scratch("store");
    let store_arg = store.to_string_lossy().to_string();
    let mut server = Server::start(
        &dir,
        &[
            ("CHISEL_STORAGE_DIR", &store_arg),
            ("CHISEL_MCP_WAIT_SECS", "0"),
            ("CHISEL_JOB_PACE_MS", "300"),
            ("MEM_HARNESS_TOOL_PREFIX", "chisel_"),
        ],
    );
    let (indexing, steps, is_error) =
        server.call("suggest_tests", r#"{"file_path":"src/geom.rs"}"#);
    assert!(
        !is_error,
        "cold-start indexing must return a structured non-error envelope: {indexing:?}"
    );
    assert_eq!(s(&indexing, "status"), "indexing", "{indexing:?}");
    assert_eq!(s(&indexing, "health"), "INDEXING", "{indexing:?}");
    assert!(!s(&indexing, "progress").is_empty(), "{indexing:?}");
    let job = s(&indexing, "job_id").to_string();
    assert!(job.starts_with("job-"), "{indexing:?}");
    assert!(
        s(&indexing, "summary").contains(&format!("Call chisel_job_status with job_id {job}")),
        "{indexing:?}"
    );
    assert_eq!(s(&steps[0], "tool"), "chisel_job_status", "{steps:?}");
    // waitSeconds 0 reads progress at once.
    let started = Instant::now();
    let (now, _, _) = server.call(
        "job_status",
        &format!(r#"{{"job_id":"{job}","waitSeconds":0}}"#),
    );
    assert!(
        started.elapsed().as_secs() < 2,
        "waitSeconds 0 answers at once"
    );
    assert!(matches!(s(&now, "status"), "queued" | "running"), "{now:?}");
    assert!(!s(&now, "summary").is_empty(), "{now:?}");
    // CHISEL_MCP_WAIT_SECS caps the default wait for a short-timeout client; waitSeconds beats it
    // (with no cap set, the default is until the job ends: the next test).
    let (done, _, is_error) = server.call(
        "job_status",
        &format!(r#"{{"job_id":"{job}","waitSeconds":120}}"#),
    );
    assert!(!is_error, "{done:?}");
    assert_eq!(s(&done, "status"), "completed", "{done:?}");
    assert!(
        s(&done, "summary").starts_with("analyze completed: 4 code files"),
        "{done:?}"
    );
    let (answer, _, is_error) = server.call("suggest_tests", r#"{"file_path":"src/geom.rs"}"#);
    assert!(
        !is_error && format!("{answer:?}").contains("yaw_doubles"),
        "{answer:?}"
    );
    // An unknown job is not_found, loudly.
    let (missing, _, is_error) = server.call("job_status", r#"{"job_id":"job-1"}"#);
    assert!(
        is_error && s(&missing, "status") == "not_found",
        "{missing:?}"
    );
}

#[test]
fn analyze_blocks_until_done_unless_wait_seconds_and_a_job_has_a_time_limit() {
    let dir = repo();
    let store = scratch("store");
    let store_arg = store.to_string_lossy().to_string();
    let mut server = Server::start(
        &dir,
        &[
            ("CHISEL_STORAGE_DIR", &store_arg),
            ("CHISEL_JOB_PACE_MS", "300"),
        ],
    );
    // Default: blocks and returns the result.
    let (result, _, is_error) = server.call("analyze", "{}");
    assert!(
        !is_error && result.get("code_files_scanned").and_then(|v| v.as_i64()) == Some(4),
        "{result:?}"
    );
    assert!(!format!("{result:?}").contains("start_job"), "{result:?}");
    // waitSeconds: an early answer with the job.
    let (early, steps, _) = server.call("analyze", r#"{"force":true,"waitSeconds":0}"#);
    assert!(
        matches!(s(&early, "status"), "queued" | "running"),
        "{early:?}"
    );
    let job = s(&early, "job_id").to_string();
    assert!(
        s(&early, "summary").contains(&format!("Call job_status with job_id {job}")),
        "{early:?}"
    );
    assert_eq!(s(&steps[0], "tool"), "job_status");
    let (done, _, _) = server.call("job_status", &format!(r#"{{"job_id":"{job}"}}"#));
    assert_eq!(s(&done, "status"), "completed", "{done:?}");
    drop(server);

    // Past CHISEL_JOB_TIME_LIMIT_SECS the job stops and fails, saying why.
    let dir = repo();
    let store = scratch("store");
    let store_arg = store.to_string_lossy().to_string();
    let mut server = Server::start(
        &dir,
        &[
            ("CHISEL_STORAGE_DIR", &store_arg),
            ("CHISEL_JOB_PACE_MS", "1500"),
            ("CHISEL_JOB_TIME_LIMIT_SECS", "1"),
        ],
    );
    let (early, _, _) = server.call("analyze", r#"{"waitSeconds":0}"#);
    let job = s(&early, "job_id").to_string();
    let (failed, _, is_error) = server.call("job_status", &format!(r#"{{"job_id":"{job}"}}"#));
    assert!(is_error, "a failed job is as loud as an error: {failed:?}");
    assert_eq!(s(&failed, "status"), "failed", "{failed:?}");
    assert!(
        s(&failed, "summary").contains("job time limit (1 s, CHISEL_JOB_TIME_LIMIT_SECS)"),
        "{failed:?}"
    );
}

#[test]
fn no_hint_names_a_switched_off_tool_and_tools_are_named_as_the_agent_sees_them() {
    let dir = repo();
    let store = scratch("store");
    let store_arg = store.to_string_lossy().to_string();
    edit(&dir.join("src/geom.rs"), "x * 2.0", "x + x");
    let off = ["risk", "history", "maintenance", "locks", "issues"];
    let mut server = Server::start(
        &dir,
        &[
            ("CHISEL_STORAGE_DIR", &store_arg),
            ("CHISEL_DISABLE", &off.join(",")),
            ("MEM_HARNESS", "1"),
            ("MEM_HARNESS_TOOL_PREFIX", "chisel_"),
        ],
    );
    let init = server.request("initialize", r#"{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"t","version":"0"}}"#);
    let mut texts = vec![(
        "instructions".to_string(),
        s(&init, "instructions").to_string(),
    )];
    assert!(
        texts[0].1.contains("chisel_diff_impact")
            && !texts[0].1.contains("project_dir")
            && !texts[0].1.contains("serve-mcp"),
        "{}",
        texts[0].1
    );
    let calls = [
        ("diff_impact", "{}".to_string()),
        (
            "suggest_tests",
            r#"{"file_path":"src/geom.rs"}"#.to_string(),
        ),
        ("impact", r#"{"files":["src/shapes.rs"]}"#.to_string()),
        ("stats", "{}".to_string()),
        ("update", "{}".to_string()),
        ("analyze", "{}".to_string()),
        ("analyze", r#"{"force":true,"waitSeconds":0}"#.to_string()),
        (
            "record_result",
            r#"{"test_id":"tests/t.rs:yaw_doubles","passed":false,"message":"boom"}"#.to_string(),
        ),
        (
            "record_result",
            r#"{"test_id":"tests/t.rs:yaw_doubles","passed":true}"#.to_string(),
        ),
        ("job_status", r#"{"job_id":"job-0"}"#.to_string()),
        ("suggest_tests", "{}".to_string()),
    ];
    for (name, args) in &calls {
        let (result, steps, _) = server.call(name, args);
        if s(&result, "status") == "running" || s(&result, "status") == "queued" {
            let job = s(&result, "job_id").to_string();
            let (done, more, _) = server.call("job_status", &format!(r#"{{"job_id":"{job}"}}"#));
            strings(&done, "", &mut texts);
            for step in &more {
                strings(step, "", &mut texts);
            }
        }
        strings(&result, "", &mut texts);
        for step in &steps {
            let tool = s(step, "tool");
            assert!(
                tool.is_empty() || tool.starts_with("chisel_"),
                "{name}: {step:?}"
            );
            strings(step, "", &mut texts);
        }
    }
    let hidden: Vec<&str> = chisel::TOOL_NAMES
        .iter()
        .copied()
        .filter(|t| chisel::tool_groups::group_of(t).is_some_and(|g| off.contains(&g)))
        .collect();
    assert!(
        hidden.contains(&"start_job")
            && hidden.contains(&"risk_map")
            && !hidden.contains(&"job_status"),
        "{hidden:?}"
    );
    for (key, text) in &texts {
        if matches!(
            key.as_str(),
            "test_id" | "file_path" | "tree" | "evidence" | "job_id"
        ) {
            continue;
        }
        for tool in &hidden {
            // A one-word tool name is also an English word ("an issue", "history"): only a call
            // of it counts.
            let named = if tool.contains('_') {
                mentions(text, tool)
            } else {
                mentions(text, &format!("Call {tool}")) || mentions(text, &format!("call {tool}"))
            };
            assert!(
                !named && !mentions(text, &format!("chisel_{tool}")),
                "a hint names switched-off {tool} ({key}): {text}"
            );
        }
        for tool in chisel::TOOL_NAMES.iter().filter(|t| t.contains('_')) {
            assert!(
                !mentions(text, tool),
                "{tool} is named without the harness prefix ({key}): {text}"
            );
        }
    }
}

#[test]
fn ready_reads_counters_and_says_what_to_do() {
    let dir = repo();
    let store = scratch("store").join("chisel");
    let store_arg = store.to_string_lossy().to_string();
    let env = [("CHISEL_STORAGE_DIR", store_arg.as_str())];
    let ready = |vars: &[(&str, &str)]| -> Value {
        let (code, out, err) = cli(&dir, &["ready", "--json"], vars);
        assert_eq!(code, 0, "{err}");
        assert_eq!(out.trim().lines().count(), 1, "one line: {out}");
        json_of(&out)
    };
    let missing = ready(&env);
    assert_eq!(
        (
            s(&missing, "state"),
            missing.get("ready").and_then(|v| v.as_bool())
        ),
        ("missing", Some(false)),
        "{missing:?}"
    );
    assert_eq!(s(&missing, "fix"), "chisel analyze");
    assert!(!store.exists(), "ready creates nothing");
    let harness = ready(&[
        env[0],
        ("MEM_HARNESS", "1"),
        ("MEM_HARNESS_TOOL_PREFIX", "chisel_"),
    ]);
    assert_eq!(s(&harness, "fix"), "chisel_analyze", "{harness:?}");
    // Results only: the snapshot exists and holds no analysis.
    cli(
        &dir,
        &["record-result", "tests/t.rs:yaw_doubles", "--passed"],
        &env,
    );
    let empty = ready(&env);
    assert_eq!(s(&empty, "state"), "empty", "{empty:?}");
    cli(&dir, &["analyze"], &env);
    assert!(store.join("counts.json").is_file());
    let started = Instant::now();
    let fine = ready(&env);
    assert!(started.elapsed().as_millis() < 3000);
    assert_eq!(
        (
            s(&fine, "state"),
            fine.get("ready").and_then(|v| v.as_bool())
        ),
        ("ready", Some(true)),
        "{fine:?}"
    );
    assert!(s(&fine, "summary").starts_with("4 code files,"), "{fine:?}");
    assert_eq!(s(&fine, "tool"), "chisel");
    assert_eq!(s(&fine, "version"), env!("CARGO_PKG_VERSION"));
    // A new commit: still ready, the next read call refreshes it; nothing to fix (0.27.0).
    edit(&dir.join("src/geom.rs"), "x * 2.0", "x + x");
    git(&dir, &["commit", "-qam", "yaw"]);
    let behind = ready(&env);
    assert_eq!(s(&behind, "state"), "ready", "{behind:?}");
    assert!(
        behind.get("fix").is_some_and(|f| f.as_str().is_none()),
        "{behind:?}"
    );
    assert!(
        s(&behind, "summary").contains("1 commit behind, the next read call brings it up to date"),
        "{behind:?}"
    );
    // A snapshot that cannot be read is damaged (`health: ERROR`, exits 1).
    fs::write(store.join("store"), "not json").unwrap();
    let (d_code, d_out, d_err) = cli(&dir, &["ready", "--json"], &env);
    assert_eq!(
        d_code, 1,
        "damaged store must exit 1: out={d_out} err={d_err}"
    );
    let damaged = json_of(&d_out);
    assert_eq!(s(&damaged, "state"), "damaged", "{damaged:?}");
    assert_eq!(s(&damaged, "health"), "ERROR", "{damaged:?}");
}

#[test]
fn read_only_tools_are_annotated() {
    let list = chisel::schemas::tool_list_json();
    let tools = list.get("tools").and_then(|v| v.as_array()).unwrap();
    let read_only = |name: &str| {
        tools
            .iter()
            .find(|t| s(t, "name") == name)
            .and_then(|t| t.get("annotations"))
            .and_then(|a| a.get("readOnlyHint"))
            .and_then(|v| v.as_bool())
            == Some(true)
    };
    for name in [
        "diff_impact",
        "suggest_tests",
        "impact",
        "stats",
        "job_status",
        "risk_map",
        "coupling",
        "issues",
    ] {
        assert!(read_only(name), "{name}");
    }
    for name in [
        "record_result",
        "cancel_job",
        "start_job",
        "optimize_storage",
        "acquire_file_lock",
        "release_file_lock",
    ] {
        assert!(!read_only(name), "{name}");
    }
}

#[test]
fn results_carry_evidence_open_issues_and_diff_impact_says_what_has_not_run_on_this_tree() {
    let dir = repo();
    let (code, _, err) = cli(&dir, &["analyze"], &[]);
    assert_eq!(code, 0, "{err}");
    edit(&dir.join("src/geom.rs"), "x * 2.0", "x + x");
    let mut server = Server::start(&dir, &[]);
    let (before, _, _) = server.call("diff_impact", "{}");
    assert!(
        before.get("not_run_on_tree").is_none(),
        "a project that records nothing is not told: {before:?}"
    );
    // A failure opens an issue; the reply names it and the evidence pointer.
    let (failed, _, _) = server.call("record_result", r#"{"test_id":"tests/t.rs:yaw_doubles","passed":false,"message":"assertion failed: left 2 right 3"}"#);
    assert_eq!(
        s(&failed, "evidence"),
        "chisel:.chisel/store#test:tests/t.rs:yaw_doubles",
        "{failed:?}"
    );
    assert_eq!(s(&failed, "issue_status"), "opened", "{failed:?}");
    let issue = s(&failed, "issue").to_string();
    let (open, _, _) = server.call("issues", "{}");
    assert_eq!(
        open.get("open").and_then(|v| v.as_i64()),
        Some(1),
        "{open:?}"
    );
    let (again, _, _) = server.call("record_result", r#"{"test_id":"tests/t.rs:yaw_doubles","passed":false,"message":"assertion failed: left 2 right 3"}"#);
    assert_eq!(
        (s(&again, "issue"), s(&again, "issue_status")),
        (issue.as_str(), "open"),
        "{again:?}"
    );
    // The same tree now has a failing result for one reached test, and none for the other.
    let (mid, _, _) = server.call("diff_impact", "{}");
    let on_tree = mid
        .get("tested_on_tree")
        .unwrap_or_else(|| panic!("{mid:?}"));
    assert_eq!(
        on_tree.get("failed").and_then(|v| v.as_i64()),
        Some(1),
        "{mid:?}"
    );
    let not_run: Vec<&str> = mid
        .get("not_run_on_tree")
        .and_then(|v| v.as_array())
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(
        not_run.contains(&"tests/t.rs:aligned_past_one")
            && !not_run.contains(&"tests/t.rs:yaw_doubles"),
        "{mid:?}"
    );
    // A pass with no code change closes the issue, which stays in view as flaky.
    let (passed, _, _) = server.call(
        "record_result",
        r#"{"test_id":"tests/t.rs:yaw_doubles","passed":true}"#,
    );
    assert_eq!(
        (s(&passed, "issue"), s(&passed, "issue_status")),
        (issue.as_str(), "closed"),
        "{passed:?}"
    );
    assert!(
        s(&passed, "tree").len() >= 40
            && passed.get("dirty").and_then(|v| v.as_bool()) == Some(true),
        "{passed:?}"
    );
    let (listed, _, _) = server.call("issues", "{}");
    assert_eq!(
        listed.get("open").and_then(|v| v.as_i64()),
        Some(0),
        "{listed:?}"
    );
    let flaky = listed
        .get("flaky")
        .and_then(|v| v.as_array())
        .unwrap_or_else(|| panic!("{listed:?}"));
    assert_eq!(s(&flaky[0], "test"), "tests/t.rs:yaw_doubles", "{listed:?}");
    let (_, _, _) = server.call(
        "record_result",
        r#"{"test_id":"tests/t.rs:aligned_past_one","passed":true}"#,
    );
    let (after, _, _) = server.call("diff_impact", "{}");
    assert_eq!(
        after
            .get("tested_on_tree")
            .and_then(|t| t.get("passed"))
            .and_then(|v| v.as_i64()),
        Some(2),
        "{after:?}"
    );
    assert_eq!(
        after
            .get("not_run_on_tree")
            .and_then(|v| v.as_array())
            .map(|a| a.len()),
        Some(0),
        "{after:?}"
    );
    // Another edit is another tree: nothing has run on it.
    edit(&dir.join("src/geom.rs"), "x + x", "x * 2.0 + 0.0");
    let (later, _, _) = server.call("diff_impact", "{}");
    assert!(
        later
            .get("not_run_on_tree")
            .and_then(|v| v.as_array())
            .is_some_and(|a| a.len() == 2),
        "{later:?}"
    );
}

#[test]
fn a_worktree_branch_with_a_function_added_and_one_deleted() {
    let dir = repo();
    let (code, _, err) = cli(&dir, &["analyze"], &[]);
    assert_eq!(code, 0, "{err}");
    let wt = scratch("wt").join("lane");
    git(
        &dir,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "lane",
            wt.to_str().unwrap(),
            "main",
        ],
    );
    // perimeter deleted (its test removed with it), diagonal added with a test of its own.
    fs::write(wt.join("src/shapes.rs"), "pub fn area(w: f32, h: f32) -> f32 {\n    w * h\n}\n\npub fn diagonal(w: f32, h: f32) -> f32 {\n    (w * w + h * h).sqrt()\n}\n").unwrap();
    let tests = TESTS
        .replace(
            "use sample::shapes::{area, perimeter};",
            "use sample::shapes::{area, diagonal};",
        )
        .replace(
            "#[test]\nfn perimeter_adds() {\n    assert_eq!(perimeter(2.0, 3.0), 10.0);\n}\n",
            "#[test]\nfn diagonal_of_three_four() {\n    assert_eq!(diagonal(3.0, 4.0), 5.0);\n}\n",
        );
    fs::write(wt.join("tests/t.rs"), tests).unwrap();
    git(&wt, &["commit", "-qam", "diagonal for perimeter"]);
    let wt_arg = wt.to_string_lossy().replace('\\', "\\\\");
    let mut server = Server::start(&dir, &[]);
    let (diff, _, is_error) =
        server.call("diff_impact", &format!(r#"{{"worktree_root":"{wt_arg}"}}"#));
    assert!(!is_error, "{diff:?}");
    let rows = diff
        .get("items")
        .and_then(|v| v.as_array())
        .unwrap_or_else(|| panic!("{diff:?}"));
    let ids: Vec<&str> = rows.iter().map(|r| s(r, "test_id")).collect();
    assert!(
        ids.contains(&"tests/t.rs:diagonal_of_three_four"),
        "the branch's new test of the added function: {diff:?}"
    );
    assert!(
        !ids.contains(&"tests/t.rs:perimeter_adds"),
        "the deleted test is gone on the branch: {diff:?}"
    );
    assert!(
        !ids.contains(&"tests/t.rs:yaw_doubles"),
        "geom.rs is untouched: {diff:?}"
    );
    let (added, _, _) = server.call(
        "suggest_tests",
        &format!(r#"{{"file_path":"src/shapes.rs","worktree_root":"{wt_arg}"}}"#),
    );
    let text = format!("{added:?}");
    assert!(
        text.contains("diagonal_of_three_four") && text.contains("area_multiplies"),
        "{text}"
    );
    assert!(!text.contains("perimeter_adds"), "{text}");
    // main's own answer is unchanged by the overlay.
    let (main, _, _) = server.call("suggest_tests", r#"{"file_path":"src/shapes.rs"}"#);
    let text = format!("{main:?}");
    assert!(
        text.contains("perimeter_adds") && !text.contains("diagonal_of_three_four"),
        "{text}"
    );
}

#[test]
fn behind_the_harness_the_working_directory_is_the_project() {
    let dir = scratch("plain");
    fs::write(dir.join("calc.py"), "def add(a, b):\n    return a + b\n").unwrap();
    fs::write(
        dir.join("test_calc.py"),
        "from calc import add\n\ndef test_add():\n    assert add(1, 2) == 3\n",
    )
    .unwrap();
    let store = scratch("store");
    let store_arg = store.to_string_lossy().to_string();
    let mut server = Server::start(
        &dir,
        &[("CHISEL_STORAGE_DIR", &store_arg), ("MEM_HARNESS", "1")],
    );
    let (result, _, is_error) = server.call("suggest_tests", r#"{"file_path":"calc.py"}"#);
    assert!(
        !is_error && format!("{result:?}").contains("test_add"),
        "{result:?}"
    );
}

#[test]
fn coupling_branches_lists_the_files_two_live_branches_change() {
    let dir = repo();
    for (branch, file, from, to) in [
        ("lane-a", "src/geom.rs", "x * 2.0", "x + x"),
        ("lane-b", "src/geom.rs", "yaw(x) > 1.0", "yaw(x) >= 1.0"),
        ("lane-c", "src/shapes.rs", "w * h", "h * w"),
    ] {
        git(&dir, &["checkout", "-q", "-b", branch, "main"]);
        edit(&dir.join(file), from, to);
        edit(
            &dir.join("src/lib.rs"),
            "pub mod shapes;\n",
            &format!("pub mod shapes;\n// {branch}\n"),
        );
        git(&dir, &["commit", "-qam", branch]);
    }
    git(&dir, &["checkout", "-q", "main"]);
    // A lane in a worktree with only uncommitted work counts that work.
    let wt = scratch("wt").join("lane-d");
    git(
        &dir,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "lane-d",
            wt.to_str().unwrap(),
            "main",
        ],
    );
    edit(&wt.join("src/shapes.rs"), "2.0 * (w + h)", "(w + h) * 2.0");
    let (code, out, err) = cli(&dir, &["--json", "coupling", "--branches"], &[]);
    assert_eq!(code, 0, "{err}");
    let doc = json_of(&out);
    assert_eq!(s(&doc, "base"), "main", "{out}");
    assert_eq!(
        doc.get("live_branches").and_then(|v| v.as_i64()),
        Some(4),
        "{out}"
    );
    let files: Vec<(String, usize)> = doc
        .get("files")
        .and_then(|v| v.as_array())
        .unwrap()
        .iter()
        .map(|r| {
            (
                s(r, "file_path").to_string(),
                r.get("branches")
                    .and_then(|b| b.as_array())
                    .map(|a| a.len())
                    .unwrap_or(0),
            )
        })
        .collect();
    assert_eq!(
        files,
        vec![
            ("src/lib.rs".to_string(), 3),
            ("src/geom.rs".to_string(), 2),
            ("src/shapes.rs".to_string(), 2)
        ],
        "{out}"
    );
    // Named branches only.
    let (_, out, _) = cli(
        &dir,
        &["--json", "coupling", "--branches", "lane-a,lane-c"],
        &[],
    );
    let doc = json_of(&out);
    let names: Vec<&str> = doc
        .get("files")
        .and_then(|v| v.as_array())
        .unwrap()
        .iter()
        .map(|r| s(r, "file_path"))
        .collect();
    assert_eq!(names, vec!["src/lib.rs"], "{out}");
    let (_, out, _) = cli(&dir, &["--json", "coupling"], &[]);
    assert!(
        out.contains("coupling requires file_path (or branches)"),
        "{out}"
    );
}
