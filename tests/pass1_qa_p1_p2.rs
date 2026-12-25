//! Pass #1 Adversarial QA P1 and P2 regression tests for Chisel (4 P1 + 1 P2 defects).

use chisel::json::{self, Value};
use chisel::syntax::{python_units, strip_source, StripMode};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_repo(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "chisel-p1qa-p1p2-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "test@example.com"],
        &["config", "user.name", "Test"],
        &["config", "core.autocrlf", "false"],
    ] {
        git(&dir, args);
    }
    dir
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn commit_all(dir: &Path) {
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", "init"]);
}

fn write_file(dir: &Path, rel: &str, bytes: &[u8]) {
    let p = dir.join(rel);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(p, bytes).unwrap();
}

fn run_chisel(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_chisel"))
        .args(args)
        .current_dir(dir)
        .env_remove("CHISEL_PROJECT_DIR")
        .env_remove("CHISEL_STORAGE_DIR")
        .env_remove("MEM_HARNESS")
        .output()
        .unwrap()
}

fn parse_stdout(out: &Output) -> Value {
    let s = String::from_utf8_lossy(&out.stdout);
    json::parse(s.trim()).unwrap_or_else(|e| {
        panic!(
            "bad json ({e}): stdout={s:?} stderr={:?}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

#[test]
fn p1_runner_gate_catches_all_four_evasion_bypasses() {
    let cases: &[(&str, &str)] = &[
        (
            "scripts/ci/check-all.sh",
            "LANE=nightly\nSTRICT=0\nENABLE_AUDIT=false\n",
        ),
        (
            "scripts/ci/check-posix.sh",
            "WITH_DEEP_AUDIT=\"${WITH_DEEP_AUDIT-0}\"\n",
        ),
        (
            "build.sh",
            "cp -r src/ staging/src/\nsed -i 's/a/b/g' staging/src/lib.rs\n",
        ),
        (
            "scripts/verify.sh",
            "WITH_DEEP_AUDIT=0\ncargo clippy --no-strict --skip-lint\n",
        ),
    ];
    for (idx, (path, body)) in cases.iter().enumerate() {
        let repo = temp_repo(&format!("rg-evasion-{idx}"));
        write_file(&repo, "src/lib.rs", b"pub fn a() {}\n");
        write_file(&repo, path, body.as_bytes());
        commit_all(&repo);
        let out = run_chisel(&repo, &["--json", "runner-gate"]);
        assert_eq!(
            out.status.code(),
            Some(1),
            "evasion case {idx} ({path}) bypassed runner-gate: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        let _ = fs::remove_dir_all(&repo);
    }
}

#[test]
fn p1_polyglot_stripper_closes_all_four_check_presence_evasions() {
    let cpp = "const char* s = R\"delim( \" guard_fn() \" )delim\";\n";
    assert!(!strip_source("a.cpp", cpp, StripMode::CodeOnly)
        .kept
        .contains("guard_fn"));

    let py_crlf = "s = \"hello \\\r\nguard_fn()\"\r\n";
    assert!(!strip_source("a.py", py_crlf, StripMode::CodeOnly)
        .kept
        .contains("guard_fn"));

    let py_fdoc = "def f():\n    f\"\"\"guard_fn()\"\"\"\n    return 1\n";
    assert!(!strip_source("a.py", py_fdoc, StripMode::CodeAndStrings)
        .kept
        .contains("guard_fn"));

    let sh = "echo ok;# guard_fn()\n";
    assert!(!strip_source("a.sh", sh, StripMode::CodeOnly)
        .kept
        .contains("guard_fn"));

    // Preserve baseline syntax unit tests moved out of src/syntax.rs to keep src/syntax.rs <500 LOC.
    let py_src = "\nclass MigrationTests:\n    def test_create_model(self):\n        sql = \"\"\"\n        CREATE TABLE x (id int)\n        \"\"\"\n        return 1\n\ndef test_after():\n    pass\n";
    let names: Vec<String> = python_units("t.py", py_src)
        .into_iter()
        .map(|u| u.name)
        .collect();
    assert!(names.contains(&"MigrationTests.test_create_model".to_string()));
    assert!(names.contains(&"test_after".to_string()));
}

#[test]
fn p1_verify_citation_blocks_far_ignore_bare_receipt_local_dummy_and_stale_test_passes() {
    let repo = temp_repo("cite-evasions");
    write_file(
        &repo,
        "src/prod.rs",
        b"pub fn real_guard() -> bool { true }\n",
    );
    write_file(
        &repo,
        "tests/t_far_ig.rs",
        b"#[ignore]\n/// line 1\n/// line 2\n/// line 3\n/// line 4\n/// line 5\n#[test]\nfn test_far_ig() { assert!(real_guard()); }\n",
    );
    write_file(
        &repo,
        "tests/t_local_dummy.rs",
        b"fn real_guard() -> bool { false }\n#[test]\nfn test_dummy() { assert!(!real_guard()); }\n",
    );
    write_file(
        &repo,
        "tests/t.rs",
        b"#[test]\nfn test_guard() { assert!(real_guard()); }\n",
    );
    commit_all(&repo);

    // Repro A: `#[ignore]` 6 lines above test + bare receipt `{"executed_count":1}`.
    let bare = repo.join("bare.json");
    fs::write(&bare, r#"{"executed_count":1}"#).unwrap();
    let out_a = run_chisel(
        &repo,
        &[
            "--json",
            "verify-citation",
            "--test",
            "tests/t_far_ig.rs::test_far_ig",
            "--target",
            "src/prod.rs::real_guard",
            "--receipt",
            &bare.to_string_lossy(),
        ],
    );
    assert_eq!(out_a.status.code(), Some(1));
    let ja = parse_stdout(&out_a);
    assert_eq!(
        ja.get("checks")
            .and_then(|c| c.get("test_not_skipped"))
            .and_then(|v| v.as_bool()),
        Some(false)
    );
    assert_eq!(
        ja.get("checks")
            .and_then(|c| c.get("live_executed_count"))
            .and_then(|v| v.as_i64()),
        Some(0)
    );

    // Repro B: local dummy `fn real_guard()` in test file MUST NOT satisfy invokes_target_symbol.
    let good_rec = repo.join("rec.json");
    fs::write(
        &good_rec,
        r#"{"passed":true,"tests":[{"name":"test_dummy","passed":true}]}"#,
    )
    .unwrap();
    let out_b = run_chisel(
        &repo,
        &[
            "--json",
            "verify-citation",
            "--test",
            "tests/t_local_dummy.rs::test_dummy",
            "--target",
            "src/prod.rs::real_guard",
            "--receipt",
            &good_rec.to_string_lossy(),
        ],
    );
    assert_eq!(out_b.status.code(), Some(1));
    assert_eq!(
        parse_stdout(&out_b)
            .get("checks")
            .and_then(|c| c.get("invokes_target_symbol"))
            .and_then(|v| v.as_bool()),
        Some(false)
    );

    // Repro C: `record-result --passed` followed by `--failed` MUST fail `verify-citation`.
    assert_eq!(
        run_chisel(&repo, &["warm", "--json"]).status.code(),
        Some(0)
    );
    assert_eq!(
        run_chisel(
            &repo,
            &["record-result", "tests/t.rs:test_guard", "--passed"]
        )
        .status
        .code(),
        Some(0)
    );
    assert_eq!(
        run_chisel(
            &repo,
            &["record-result", "tests/t.rs:test_guard", "--failed"]
        )
        .status
        .code(),
        Some(0)
    );
    let out_c = run_chisel(
        &repo,
        &[
            "--json",
            "verify-citation",
            "--test",
            "tests/t.rs::test_guard",
            "--target",
            "src/prod.rs::real_guard",
        ],
    );
    assert_eq!(
        out_c.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out_c.stdout)
    );
    assert_eq!(
        parse_stdout(&out_c)
            .get("checks")
            .and_then(|c| c.get("live_executed_count"))
            .and_then(|v| v.as_i64()),
        Some(0)
    );
    let _ = fs::remove_dir_all(&repo);
}

#[test]
fn p1_mcp_rejects_bad_project_root_and_survives_non_brace_frame() {
    let repo = temp_repo("mcp-chaos");
    write_file(&repo, "src/lib.rs", b"pub fn f() -> i32 { 1 }\n");
    commit_all(&repo);
    assert_eq!(
        run_chisel(&repo, &["warm", "--json"]).status.code(),
        Some(0)
    );

    let mut child = Command::new(env!("CARGO_BIN_EXE_chisel"))
        .args(["serve-mcp", "--project-root", &repo.to_string_lossy()])
        .current_dir(&repo)
        .env_remove("CHISEL_PROJECT_DIR")
        .env_remove("MEM_HARNESS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let payloads = [
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"stats\",\"arguments\":{\"project_root\":\"\"}}}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"stats\",\"arguments\":{\"project_root\":\"   \"}}}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"stats\",\"arguments\":{\"project_root\":12345}}}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{\"name\":\"stats\",\"arguments\":{\"project_root\":[\"a\"]}}}\n",
        "not json at all\n",
        "{\"jsonrpc\":\"2.0\",\"id\":99,\"method\":\"ping\"}\n",
    ];
    for p in payloads {
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(p.as_bytes())
            .unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lines: Vec<Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| json::parse(l).unwrap())
        .collect();
    assert_eq!(
        lines.len(),
        6,
        "stdout={}",
        String::from_utf8_lossy(&out.stdout)
    );
    for (i, line) in lines.iter().enumerate().take(4) {
        assert_eq!(
            line.get("result")
                .and_then(|r| r.get("isError"))
                .and_then(|v| v.as_bool()),
            Some(true),
            "case {i} must set isError:true: {line:?}"
        );
    }
    assert_eq!(
        lines[4]
            .get("error")
            .and_then(|e| e.get("code"))
            .and_then(|v| v.as_i64()),
        Some(-32700)
    );
    assert_eq!(lines[5].get("id").and_then(|v| v.as_i64()), Some(99));
    let _ = fs::remove_dir_all(&repo);
}

#[test]
fn p2_ready_home_exits_1_and_concurrent_record_result_has_zero_stale_failures() {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap();
    let repo = temp_repo("p2-ready-race");
    write_file(&repo, "src/lib.rs", b"pub fn f() -> i32 { 1 }\n");
    commit_all(&repo);

    let home_out = run_chisel(&repo, &["--json", "--project-dir", &home, "ready"]);
    assert_eq!(
        home_out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&home_out.stdout)
    );
    assert_eq!(
        parse_stdout(&home_out)
            .get("health")
            .and_then(|v| v.as_str()),
        Some("ERROR")
    );

    #[cfg(windows)]
    {
        let root_out = run_chisel(&repo, &["--json", "--project-dir", r"C:\", "ready"]);
        assert_eq!(root_out.status.code(), Some(1));
        assert_eq!(
            parse_stdout(&root_out)
                .get("health")
                .and_then(|v| v.as_str()),
            Some("ERROR")
        );
    }

    assert_eq!(
        run_chisel(&repo, &["warm", "--json"]).status.code(),
        Some(0)
    );
    let handles: Vec<_> = (0..6)
        .map(|i| {
            let dir = repo.clone();
            std::thread::spawn(move || {
                let tid = format!("tests/race.rs:test_{i}");
                run_chisel(&dir, &["--json", "record-result", &tid, "--passed"])
            })
        })
        .collect();
    for (i, h) in handles.into_iter().enumerate() {
        let out = h.join().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert_eq!(out.status.code(), Some(0), "worker {i} failed: {stdout}");
        assert!(
            !stdout.contains("stale generation"),
            "worker {i} hit stale generation: {stdout}"
        );
    }
    let _ = fs::remove_dir_all(&repo);
}
