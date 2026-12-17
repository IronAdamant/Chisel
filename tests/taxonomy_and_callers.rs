//! Wave 2F (Chisel v0.28.0) failure-taxonomy, denominator-honesty, git-locks, and polyglot-caller tests:
//! - Contract 4: 5-way failure taxonomy + deterministic next_role routing
//! - IDEA-12 C2 + Contract 1: denominator honesty across 6 runners & 5-state tool_ledger
//! - Bonus #18: GIT_OPTIONAL_LOCKS=0 + --no-optional-locks on git commands
//! - 2.8.2: cross-file transitive callers for Python, TS/JS, and Go

use chisel::engine::{classify_failure, FailureClass, NextRole};
use chisel::gate_checks::ToolStatus;
use chisel::json::{self, Value};
use chisel::test_output::parse as parse_test_output;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

fn scratch(name: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let p = std::env::temp_dir().join(format!(
        "chisel-tc-{name}-{t}-{}",
        N.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&p).unwrap();
    p
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args([
            "-c",
            "user.email=t@example.com",
            "-c",
            "user.name=Tester",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_DATE", "2026-12-14T00:00:00+00:00")
        .env("GIT_COMMITTER_DATE", "2026-12-14T00:00:00+00:00")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn chisel_run(dir: &Path, args: &[&str], stdin_data: &str) -> (i32, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_chisel"))
        .args(args)
        .arg("--project-dir")
        .arg(dir)
        .current_dir(dir)
        .env_remove("CHISEL_PROJECT_DIR")
        .env_remove("CHISEL_STORAGE_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(stdin_data.as_bytes());
    }
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn write_files(dir: &Path, files: &[(&str, &str)]) {
    for (rel, content) in files {
        let p = dir.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, content).unwrap();
    }
}

fn init_git(dir: &Path) {
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "init"]);
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("")
}

#[test]
fn five_way_failure_taxonomy_and_routing() {
    assert_eq!(
        classify_failure("assertion `left == right` failed", "", false, 1, 0),
        (FailureClass::DeterministicRegression, NextRole::Builder)
    );
    assert_eq!(
        classify_failure("assertion `left == right` failed", "", false, 3, 0),
        (FailureClass::DeterministicRegression, NextRole::Debugger)
    );
    assert_eq!(
        classify_failure("connection reset by peer", "", false, 1, 0),
        (FailureClass::IntermittentFlake, NextRole::Runner)
    );
    assert_eq!(
        classify_failure("timed out waiting for lock", "", true, 3, 1),
        (FailureClass::IntermittentFlake, NextRole::Debugger)
    );
    assert_eq!(
        classify_failure(
            "probatio: mutation survivor at src/a.rs:12",
            "",
            false,
            1,
            0
        ),
        (FailureClass::MutationSurvivor, NextRole::Builder)
    );
    assert_eq!(
        classify_failure(
            "p99 latency exceeded budget: 412ms > 200ms",
            "",
            false,
            1,
            0
        ),
        (FailureClass::SloRegression, NextRole::Debugger)
    );
    assert_eq!(
        classify_failure(
            "ModuleNotFoundError: No module named 'foo'",
            "",
            false,
            1,
            0
        ),
        (FailureClass::HarnessOrFixtureDefect, NextRole::Coordinator)
    );

    // End-to-end capture -> issue & issues expose failure_class and next_role.
    let dir = scratch("taxonomy");
    write_files(
        &dir,
        &[
            (".gitignore", ".chisel/\n"),
            ("calc.py", "def sub(a, b):\n    return a + b\n"),
            (
                "tests/test_calc.py",
                "from calc import sub\ndef test_sub():\n    assert sub(5, 3) == 2\n",
            ),
        ],
    );
    init_git(&dir);
    assert_eq!(chisel_run(&dir, &["analyze", "--json"], "").0, 0);
    let fail_out =
        "FAILED tests/test_calc.py::test_sub - AssertionError: assert 8 == 2\n=== 1 failed in 0.02s ===\n";
    assert_eq!(
        chisel_run(&dir, &["capture", "--command", "pytest"], fail_out).0,
        0
    );
    let (_, i1_out, _) = chisel_run(&dir, &["issue", "I1", "--json"], "");
    let i1 = json::parse(&i1_out).unwrap();
    assert_eq!(
        s(&i1, "failure_class"),
        "deterministic_regression",
        "{i1_out}"
    );
    assert_eq!(s(&i1, "next_role"), "builder", "{i1_out}");

    // Passing on the exact same tree closes I1 as flaky -> intermittent_flake + runner.
    let pass_out = "tests/test_calc.py::test_sub PASSED\n=== 1 passed in 0.01s ===\n";
    assert_eq!(
        chisel_run(&dir, &["capture", "--command", "pytest"], pass_out).0,
        0
    );
    let (_, i1_after, _) = chisel_run(&dir, &["issue", "I1", "--json"], "");
    let i1_flaky = json::parse(&i1_after).unwrap();
    assert_eq!(
        s(&i1_flaky, "failure_class"),
        "intermittent_flake",
        "{i1_after}"
    );
    assert_eq!(s(&i1_flaky, "next_role"), "runner", "{i1_after}");
}

#[test]
fn issues_default_all_false_emits_per_item_failure_class_and_next_role() {
    let dir = scratch("issues-all-false");
    write_files(
        &dir,
        &[
            (".gitignore", ".chisel/\n"),
            ("calc.py", "def sub(a, b):\n    return a + b\n"),
            (
                "tests/test_calc.py",
                "from calc import sub\ndef test_sub():\n    assert sub(5, 3) == 2\n",
            ),
        ],
    );
    init_git(&dir);
    assert_eq!(chisel_run(&dir, &["analyze", "--json"], "").0, 0);
    let fail_out =
        "FAILED tests/test_calc.py::test_sub - AssertionError: assert 8 == 2\n=== 1 failed in 0.02s ===\n";
    assert_eq!(
        chisel_run(&dir, &["capture", "--command", "pytest"], fail_out).0,
        0
    );

    // Default `issues` (`all=false`) MUST emit per-item `failure_class` alongside `next_role`.
    let (code, open_out, err) = chisel_run(&dir, &["issues", "--json"], "");
    assert_eq!(code, 0, "{err}");
    let open_doc = json::parse(&open_out).unwrap();
    let items = open_doc.get("items").and_then(|v| v.as_array()).unwrap();
    assert_eq!(items.len(), 1, "{open_out}");
    assert!(
        items[0].get("status").is_none(),
        "default all=false omits status: {open_out}"
    );
    assert_eq!(
        s(&items[0], "failure_class"),
        "deterministic_regression",
        "{open_out}"
    );
    assert_eq!(s(&items[0], "next_role"), "builder", "{open_out}");
    assert_eq!(
        open_doc
            .get("failure_classes")
            .and_then(|fc| fc.get("deterministic_regression"))
            .and_then(|v| v.as_i64()),
        Some(1),
        "{open_out}"
    );

    // `issues --all` (`all=true`) continues emitting `status`, `failure_class`, and `next_role`.
    let (code_all, all_out, err_all) = chisel_run(&dir, &["issues", "--all", "--json"], "");
    assert_eq!(code_all, 0, "{err_all}");
    let all_doc = json::parse(&all_out).unwrap();
    let all_items = all_doc.get("items").and_then(|v| v.as_array()).unwrap();
    assert_eq!(all_items.len(), 1, "{all_out}");
    assert_eq!(s(&all_items[0], "status"), "open", "{all_out}");
    assert_eq!(
        s(&all_items[0], "failure_class"),
        "deterministic_regression",
        "{all_out}"
    );
    assert_eq!(s(&all_items[0], "next_role"), "builder", "{all_out}");
}

/// Child helper for `skipped_tests_fail_closed_with_nonzero_exit_in_capture_and_run`.
#[test]
fn helper_fake_skipped_runner() {
    match std::env::var("CHISEL_FAKE_SKIPPED_RUNNER").ok().as_deref() {
        Some("skip") => {
            println!("running 2 tests");
            println!("test alpha ... ok");
            println!("test beta ... ignored");
            println!("test result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out");
            std::process::exit(0);
        }
        Some("pass") => {
            println!("running 2 tests");
            println!("test alpha ... ok");
            println!("test beta ... ok");
            println!("test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out");
            std::process::exit(0);
        }
        _ => {}
    }
}

#[test]
fn skipped_tests_pass_by_default_and_fail_under_strict_skips() {
    let dir = scratch("skip-exit");
    write_files(
        &dir,
        &[
            (".gitignore", ".chisel/\n"),
            ("src/lib.rs", "pub fn f() -> i32 { 1 }\n"),
        ],
    );
    init_git(&dir);
    assert_eq!(chisel_run(&dir, &["analyze", "--json"], "").0, 0);

    // 1. `capture --json` passes (exit 0) on a green run with skips and reports skipped_tests.
    let cargo_skip =
        "running 2 tests\ntest a ... ok\ntest b ... ignored\ntest result: ok. 1 passed; 0 failed; 1 ignored\n";
    let (code_c, out_c, _) = chisel_run(
        &dir,
        &["capture", "--json", "--command", "cargo test"],
        cargo_skip,
    );
    assert_eq!(
        code_c, 0,
        "capture --json must exit 0 on green suite with skips by default: {out_c}"
    );
    let jc = json::parse(&out_c).unwrap();
    assert_eq!(s(&jc, "status"), "ok", "{out_c}");
    assert_eq!(jc.get("skipped").and_then(|v| v.as_i64()), Some(1));
    assert_eq!(
        jc.get("skipped_tests").and_then(|v| v.as_array()),
        Some(&[Value::String("b".into())][..]),
        "{out_c}"
    );
    assert!(jc.get("skipped_more").is_none(), "{out_c}");
    let ledger_c = &jc.get("tool_ledger").unwrap().as_array().unwrap()[0];
    assert_eq!(s(ledger_c, "status"), "PASS", "{out_c}");

    // With --strict-skips, the same output exits 1 and marks FAIL.
    let (code_strict, out_strict, _) = chisel_run(
        &dir,
        &[
            "capture",
            "--json",
            "--strict-skips",
            "--command",
            "cargo test",
        ],
        cargo_skip,
    );
    assert_eq!(code_strict, 1, "{out_strict}");
    let jst = json::parse(&out_strict).unwrap();
    assert_eq!(s(&jst, "status"), "error", "{out_strict}");
    assert_eq!(
        s(
            &jst.get("tool_ledger").unwrap().as_array().unwrap()[0],
            "status"
        ),
        "FAIL",
        "{out_strict}"
    );

    let (code_py, out_py, _) = chisel_run(
        &dir,
        &["capture", "--json", "--strict-skips", "--command", "pytest"],
        "=== 2 passed, 1 skipped in 0.05s ===\n",
    );
    assert_eq!(code_py, 1, "{out_py}");
    let jpy = json::parse(&out_py).unwrap();
    assert_eq!(
        s(
            &jpy.get("tool_ledger").unwrap().as_array().unwrap()[0],
            "status"
        ),
        "FAIL"
    );

    // More than 10 skipped tests caps `skipped_tests` at 10 and sets `skipped_more`.
    let mut many = String::from("running 13 tests\ntest ok_one ... ok\n");
    for idx in 1..=12 {
        many.push_str(&format!("test skip_{idx:02} ... ignored\n"));
    }
    many.push_str("test result: ok. 1 passed; 0 failed; 12 ignored\n");
    let (code_many, out_many, _) = chisel_run(
        &dir,
        &["capture", "--json", "--command", "cargo test"],
        &many,
    );
    assert_eq!(code_many, 0, "{out_many}");
    let jmany = json::parse(&out_many).unwrap();
    assert_eq!(jmany.get("skipped").and_then(|v| v.as_i64()), Some(12));
    assert_eq!(
        jmany
            .get("skipped_tests")
            .and_then(|v| v.as_array())
            .map(|a| a.len()),
        Some(10),
        "{out_many}"
    );
    assert_eq!(jmany.get("skipped_more").and_then(|v| v.as_i64()), Some(2));

    // Plain-text (non-`--json`) capture remains non-disruptive (exit 0).
    let (code_txt, _, _) = chisel_run(&dir, &["capture", "--command", "cargo test"], cargo_skip);
    assert_eq!(code_txt, 0);

    // Clean run without skips exits 0 with PASS tool_ledger.
    let cargo_ok =
        "running 2 tests\ntest a ... ok\ntest b ... ok\ntest result: ok. 2 passed; 0 failed; 0 ignored\n";
    let (code_ok, out_ok, _) = chisel_run(
        &dir,
        &["capture", "--json", "--command", "cargo test"],
        cargo_ok,
    );
    assert_eq!(code_ok, 0, "{out_ok}");
    let jok = json::parse(&out_ok).unwrap();
    assert_eq!(s(&jok, "status"), "ok", "{out_ok}");
    assert_eq!(
        s(
            &jok.get("tool_ledger").unwrap().as_array().unwrap()[0],
            "status"
        ),
        "PASS"
    );

    // 2. `chisel run`: passes by default on skipped tests and reports names; `--strict-skips` exits 1.
    let me = std::env::current_exe().unwrap();
    let me = me.to_string_lossy().into_owned();
    let run_helper = |mode: &str, json_flag: bool, strict: bool| -> (i32, String) {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_chisel"));
        cmd.arg("--project-dir").arg(&dir).arg("run");
        if json_flag {
            cmd.arg("--json");
        }
        if strict {
            cmd.arg("--strict-skips");
        }
        cmd.args([
            "--",
            &me,
            "helper_fake_skipped_runner",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .current_dir(&dir)
        .env("CHISEL_FAKE_SKIPPED_RUNNER", mode)
        .env_remove("CHISEL_PROJECT_DIR")
        .env_remove("CHISEL_STORAGE_DIR");
        let out = cmd.output().unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    };

    let (run_skip_code, run_skip_out) = run_helper("skip", true, false);
    assert_eq!(
        run_skip_code, 0,
        "chisel run --json must exit 0 on green suite with skips by default: {run_skip_out}"
    );
    let json_start = run_skip_out
        .find("\n{")
        .map(|i| i + 1)
        .or_else(|| run_skip_out.find('{'))
        .unwrap_or_else(|| panic!("missing JSON report in: {run_skip_out}"));
    let jrun = json::parse(&run_skip_out[json_start..]).unwrap();
    assert_eq!(s(&jrun, "status"), "ok", "{run_skip_out}");
    assert_eq!(jrun.get("skipped").and_then(|v| v.as_i64()), Some(1));
    assert_eq!(
        jrun.get("skipped_tests").and_then(|v| v.as_array()),
        Some(&[Value::String("beta".into())][..]),
        "{run_skip_out}"
    );

    let (run_strict_code, run_strict_out) = run_helper("skip", true, true);
    assert_eq!(run_strict_code, 1, "{run_strict_out}");
    let json_start = run_strict_out
        .find("\n{")
        .map(|i| i + 1)
        .or_else(|| run_strict_out.find('{'))
        .unwrap_or_else(|| panic!("missing JSON report in: {run_strict_out}"));
    let jstrict = json::parse(&run_strict_out[json_start..]).unwrap();
    assert_eq!(s(&jstrict, "status"), "error", "{run_strict_out}");
    let ledger_r = &jstrict.get("tool_ledger").unwrap().as_array().unwrap()[0];
    assert_eq!(s(ledger_r, "status"), "FAIL", "{run_strict_out}");

    let (run_skip_txt_code, run_skip_txt_out) = run_helper("skip", false, false);
    assert_eq!(run_skip_txt_code, 0, "{run_skip_txt_out}");
    assert!(
        run_skip_txt_out.contains("1 skipped test(s): beta"),
        "{run_skip_txt_out}"
    );

    let (run_strict_txt_code, run_strict_txt_out) = run_helper("skip", false, true);
    assert_eq!(run_strict_txt_code, 1, "{run_strict_txt_out}");
    assert!(
        run_strict_txt_out.contains("1 skipped test(s) (--strict-skips)"),
        "{run_strict_txt_out}"
    );

    let (run_pass_code, run_pass_out) = run_helper("pass", true, false);
    assert_eq!(run_pass_code, 0, "{run_pass_out}");
    let json_start = run_pass_out
        .find("\n{")
        .map(|i| i + 1)
        .or_else(|| run_pass_out.find('{'))
        .unwrap_or_else(|| panic!("missing JSON report in: {run_pass_out}"));
    let jpass = json::parse(&run_pass_out[json_start..]).unwrap();
    assert_eq!(s(&jpass, "status"), "ok", "{run_pass_out}");
    assert_eq!(
        s(
            &jpass.get("tool_ledger").unwrap().as_array().unwrap()[0],
            "status"
        ),
        "PASS"
    );
}

#[test]
fn denominator_honesty_across_six_runners_and_capture_json() {
    let cases = [
        (
            "cargo zero",
            "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured\n",
            0u64,
            0u64,
            0u64,
            true,
        ),
        (
            "cargo ignored",
            "running 2 tests\ntest a ... ok\ntest b ... ignored\ntest result: ok. 1 passed; 0 failed; 1 ignored\n",
            1,
            1,
            1,
            false,
        ),
        (
            "pytest zero",
            "collected 0 items\n=== no tests ran in 0.01s ===\n",
            0,
            0,
            0,
            true,
        ),
        (
            "pytest skip",
            "=== 2 passed, 1 skipped in 0.05s ===\n",
            2,
            2,
            1,
            false,
        ),
        (
            "jest zero",
            "No tests found, exiting with code 0\nTests: 0 total\n",
            0,
            0,
            0,
            true,
        ),
        (
            "vitest zero",
            "No test files found, exiting with code 0\n",
            0,
            0,
            0,
            true,
        ),
        (
            "go zero",
            "?\texample.com/demo/pkg\t[no test files]\n",
            0,
            0,
            0,
            true,
        ),
        (
            "go skip",
            "--- PASS: TestA (0.00s)\n--- SKIP: TestB (0.00s)\nok  \texample.com/demo/pkg\t0.01s\n",
            1,
            1,
            1,
            false,
        ),
        (
            "node zero",
            "TAP version 13\n# tests 0\n# pass 0\n# fail 0\n",
            0,
            0,
            0,
            true,
        ),
        (
            "node skip",
            "TAP version 13\nok 1 - a\nok 2 - b # SKIP\n# tests 2\n# pass 1\n# fail 0\n# skipped 1\n",
            1,
            1,
            1,
            false,
        ),
    ];
    for (label, text, exp_exec, exp_pass, exp_skip, exp_zero) in cases {
        let p = parse_test_output(text, None);
        assert_eq!(
            (p.executed, p.passed, p.skipped, p.zero_tests),
            (exp_exec, exp_pass, exp_skip, exp_zero),
            "{label}: {p:?}"
        );
        let strict_entry = p.tool_ledger_entry(label, Some(0), true);
        assert_eq!(
            strict_entry.status,
            ToolStatus::Fail,
            "{label} must fail under strict_skips: {strict_entry:?}"
        );
        let default_entry = p.tool_ledger_entry(label, Some(0), false);
        let want_default = if exp_zero {
            ToolStatus::Fail
        } else {
            ToolStatus::Pass
        };
        assert_eq!(
            default_entry.status, want_default,
            "{label} default policy: {default_entry:?}"
        );
    }

    let clean = parse_test_output(
        "running 2 tests\ntest a ... ok\ntest b ... ok\ntest result: ok. 2 passed; 0 failed; 0 ignored\n",
        None,
    );
    assert!(clean.passed_with_policy(true));
    assert_eq!(
        clean.tool_ledger_entry("cargo test", Some(0), false).status,
        ToolStatus::Pass
    );

    let dir = scratch("denom");
    write_files(
        &dir,
        &[
            (".gitignore", ".chisel/\n"),
            ("a.py", "def f():\n    return 1\n"),
        ],
    );
    init_git(&dir);
    let (code0, out0, _) = chisel_run(
        &dir,
        &["capture", "--json", "--command", "cargo test"],
        "running 0 tests\ntest result: ok. 0 passed; 0 failed; 0 ignored\n",
    );
    assert_eq!(code0, 1, "{out0}");
    let j0 = json::parse(&out0).unwrap();
    assert_eq!(j0.get("zero_tests").and_then(|v| v.as_bool()), Some(true));
    assert_eq!(
        s(
            &j0.get("tool_ledger").unwrap().as_array().unwrap()[0],
            "status"
        ),
        "FAIL"
    );
}

#[test]
fn git_runner_sets_no_optional_locks() {
    let cmd = chisel::git::real_git_command(".", &["status"]);
    let args: Vec<String> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        args.first().map(String::as_str),
        Some("--no-optional-locks")
    );
    let envs: Vec<(String, Option<String>)> = cmd
        .get_envs()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.map(|x| x.to_string_lossy().into_owned()),
            )
        })
        .collect();
    assert!(
        envs.iter()
            .any(|(k, v)| k == "GIT_OPTIONAL_LOCKS" && v.as_deref() == Some("0")),
        "{envs:?}"
    );
}

#[test]
fn polyglot_cross_file_transitive_callers_python_ts_go() {
    // 1. Python: aliased cross-file import + unrelated module isolation.
    let py = scratch("py-callers");
    write_files(
        &py,
        &[
            (".gitignore", ".chisel/\n"),
            ("pkg/core.py", "def compute(x):\n    return x + 1\n"),
            (
                "pkg/service.py",
                "from pkg.core import compute as calc\n\ndef run_service(x):\n    return calc(x) * 2\n",
            ),
            (
                "pkg/unrelated.py",
                "def compute(x):\n    return x\n\ndef other(x):\n    return compute(x)\n",
            ),
            (
                "tests/test_service.py",
                "from pkg.service import run_service\n\ndef test_run():\n    assert run_service(2) == 6\n",
            ),
            (
                "tests/test_unrelated.py",
                "from pkg.unrelated import other\n\ndef test_other():\n    assert other(2) == 2\n",
            ),
        ],
    );
    init_git(&py);
    assert_eq!(chisel_run(&py, &["analyze", "--json"], "").0, 0);
    fs::write(
        py.join("pkg/core.py"),
        "def compute(x):\n    return x + 2\n",
    )
    .unwrap();
    let (c, out, err) = chisel_run(&py, &["diff-impact", "--depth", "2", "--json"], "");
    assert_eq!(c, 0, "{err}");
    assert!(out.contains("tests/test_service.py:test_run"), "{out}");
    assert!(!out.contains("tests/test_unrelated.py:test_other"), "{out}");

    // 2. TypeScript: relative import across modules.
    let ts = scratch("ts-callers");
    write_files(
        &ts,
        &[
            (".gitignore", ".chisel/\n"),
            (
                "src/math.ts",
                "export function add(a: number, b: number): number {\n  return a + b;\n}\n",
            ),
            (
                "src/calc.ts",
                "import { add } from './math';\n\nexport function total(x: number): number {\n  return add(x, 10);\n}\n",
            ),
            (
                "tests/calc.test.ts",
                "import { total } from '../src/calc';\n\ntest('totals', () => {\n  expect(total(1)).toBe(11);\n});\n",
            ),
        ],
    );
    init_git(&ts);
    assert_eq!(chisel_run(&ts, &["analyze", "--json"], "").0, 0);
    fs::write(
        ts.join("src/math.ts"),
        "export function add(a: number, b: number): number {\n  return a + b + 0;\n}\n",
    )
    .unwrap();
    let (c, out, err) = chisel_run(&ts, &["diff-impact", "--depth", "2", "--json"], "");
    assert_eq!(c, 0, "{err}");
    assert!(out.contains("tests/calc.test.ts:totals"), "{out}");

    // 3. Go: cross-package exported caller + unexported cross-package isolation.
    let go = scratch("go-callers");
    write_files(
        &go,
        &[
            (".gitignore", ".chisel/\n"),
            ("go.mod", "module example.com/demo\n\ngo 1.22\n"),
            (
                "pkg/math/math.go",
                "package math\n\nfunc helper(x int) int {\n\treturn x + 1\n}\n\nfunc Add(x int) int {\n\treturn helper(x)\n}\n",
            ),
            (
                "pkg/app/app.go",
                "package app\n\nimport \"example.com/demo/pkg/math\"\n\nfunc Compute(x int) int {\n\treturn math.Add(x)\n}\n",
            ),
            (
                "pkg/app/app_test.go",
                "package app\n\nimport \"testing\"\n\nfunc TestCompute(t *testing.T) {\n\tif Compute(1) != 2 {\n\t\tt.Fatal(\"bad\")\n\t}\n}\n",
            ),
            (
                "pkg/other/other.go",
                "package other\n\nfunc helper(x int) int {\n\treturn x\n}\n\nfunc Local(x int) int {\n\treturn helper(x)\n}\n",
            ),
            (
                "pkg/other/other_test.go",
                "package other\n\nimport \"testing\"\n\nfunc TestLocal(t *testing.T) {\n\tif Local(1) != 1 {\n\t\tt.Fatal(\"bad\")\n\t}\n}\n",
            ),
        ],
    );
    init_git(&go);
    assert_eq!(chisel_run(&go, &["analyze", "--json"], "").0, 0);
    // Changing exported math.Add reaches pkg/app/app_test.go:TestCompute via pkg/app/app.go:Compute.
    fs::write(
        go.join("pkg/math/math.go"),
        "package math\n\nfunc helper(x int) int {\n\treturn x + 1\n}\n\nfunc Add(x int) int {\n\treturn helper(x) + 0\n}\n",
    )
    .unwrap();
    let (c, out, err) = chisel_run(&go, &["diff-impact", "--depth", "2", "--json"], "");
    assert_eq!(c, 0, "{err}");
    assert!(out.contains("TestCompute"), "{out}");
    assert!(!out.contains("TestLocal"), "{out}");
    // Changing unexported math.helper reaches TestCompute via math.Add -> app.Compute at depth 3,
    // and must NOT cross-match pkg/other/other.go's unexported helper -> TestLocal.
    fs::write(
        go.join("pkg/math/math.go"),
        "package math\n\nfunc helper(x int) int {\n\treturn x + 2\n}\n\nfunc Add(x int) int {\n\treturn helper(x)\n}\n",
    )
    .unwrap();
    let (c, out, err) = chisel_run(&go, &["diff-impact", "--depth", "3", "--json"], "");
    assert_eq!(c, 0, "{err}");
    assert!(out.contains("TestCompute"), "{out}");
    assert!(!out.contains("TestLocal"), "{out}");
}

#[test]
fn p1_jest_verbose_dedup_vitest_skipped_names_and_plain_zero_test_message() {
    // Jest verbose text must not double-count summary + `○ skipped` line.
    let jest_verbose = "\
PASS src/a.test.ts
  suite
    ✓ works (2 ms)
    ○ skipped flaky_one

Test Suites: 1 passed, 1 total
Tests:       1 skipped, 1 passed, 2 total
";
    let pj = parse_test_output(jest_verbose, None);
    assert_eq!(pj.passed, 1, "{pj:?}");
    assert_eq!(pj.skipped, 1, "must not double-count Jest skipped: {pj:?}");
    assert_eq!(pj.skipped_tests, vec!["flaky_one".to_string()], "{pj:?}");

    // Vitest must populate `skipped_tests` from `↓ <name>` without double-counting.
    let vitest_out = "\
 ✓ src/a.test.ts (2 tests | 1 skipped) 3ms
   ✓ adds
   ↓ skipped_one

 Test Files  1 passed (1)
      Tests  1 passed | 1 skipped (2)
";
    let pv = parse_test_output(vitest_out, None);
    assert_eq!(pv.passed, 1, "{pv:?}");
    assert_eq!(pv.skipped, 1, "{pv:?}");
    assert_eq!(pv.skipped_tests, vec!["skipped_one".to_string()], "{pv:?}");

    // Plain `chisel capture` on 0-test output must use plain words (no private jargon).
    let dir = scratch("plain-zero");
    write_files(
        &dir,
        &[
            (".gitignore", ".chisel/\n"),
            ("src/lib.rs", "pub fn f() -> i32 { 1 }\n"),
        ],
    );
    init_git(&dir);
    assert_eq!(chisel_run(&dir, &["analyze", "--json"], "").0, 0);
    let (code, out, _) = chisel_run(
        &dir,
        &["capture", "--command", "cargo test"],
        "running 0 tests\ntest result: ok. 0 passed; 0 failed; 0 ignored\n",
    );
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("chisel: 0 tests executed"), "{out}");
    assert!(
        !out.to_ascii_lowercase().contains("denominator honesty"),
        "forbidden jargon in capture output: {out}"
    );
}
