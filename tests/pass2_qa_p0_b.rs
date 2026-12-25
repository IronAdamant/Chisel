//! Pass #2 Adversarial QA P0 regression tests Part B (`CH-P2-5`..`CH-P2-7`).

use chisel::json::{self, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_repo(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "chisel-p2qa-p0b-{label}-{}-{n}",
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

fn git(dir: &Path, args: &[&str]) -> Output {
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
    out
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

fn head_tree(repo: &Path) -> String {
    let out = git(repo, &["rev-parse", "HEAD^{tree}"]);
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn ch_p2_5_rust_suppression_evasions_all_7_and_enclosing_mod() {
    let repo = temp_repo("p2-5-rust");
    write_file(
        &repo,
        "src/prod.rs",
        b"pub fn real_guard() -> bool { true }\n",
    );
    write_file(
        &repo,
        "tests/evade.rs",
        b"#[cfg(any())]\n#[test]\nfn t1() { assert!(real_guard()); }\n\
#[cfg(false)]\n#[test]\nfn t2() {}\n\
#[cfg(not(all()))]\n#[test]\nfn t3() {}\n\
#[r#ignore]\n#[test]\nfn t4() {}\n\
#[r#allow(dead_code)]\nfn f5() {}\n\
#[r#cfg_attr(all(), r#ignore)]\n#[test]\nfn t6() {}\n\
macro_rules! mk { ($a:ident, $i:item) => { #[$a] $i }; }\n\
mk!(ignore, #[test] fn t7() {});\n\
#[cfg(any())]\nmod disabled_mod {\n    #[test]\n    fn t_in_mod() { assert!(real_guard()); }\n}\n",
    );
    commit_all(&repo);

    let ss = run_chisel(&repo, &["suppress-scan", "--corpus", "--json", "--verbose"]);
    assert_eq!(
        ss.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&ss.stdout)
    );
    let sj = parse_stdout(&ss);
    let viols = sj.get("violations").and_then(|v| v.as_array()).unwrap();
    assert!(
        viols.len() >= 8,
        "expected >=8 violations, got {}: {viols:?}",
        viols.len()
    );

    let tree = head_tree(&repo);
    write_file(
        &repo,
        ".chisel/rec.json",
        format!(
            r#"{{"passed":true,"git_tree":"{tree}","tests":[{{"name":"t1","passed":true}},{{"name":"t_in_mod","passed":true}}]}}"#
        )
        .as_bytes(),
    );
    for sym in ["t1", "t_in_mod"] {
        let vc = run_chisel(
            &repo,
            &[
                "verify-citation",
                "--citation",
                &format!("tests/evade.rs::{sym} -> src/prod.rs::real_guard"),
                "--receipt",
                ".chisel/rec.json",
                "--json",
            ],
        );
        assert_eq!(
            vc.status.code(),
            Some(1),
            "sym {sym} bypassed verify-citation"
        );
        assert_eq!(
            parse_stdout(&vc)
                .get("checks")
                .and_then(|c| c.get("test_not_skipped"))
                .and_then(|v| v.as_bool()),
            Some(false),
            "sym {sym} reported test_not_skipped=true"
        );
    }
    let _ = fs::remove_dir_all(&repo);
}

#[test]
fn ch_p2_6_verify_citation_multiline_cfg_attr_nul_byte_and_unbound_receipt() {
    let repo = temp_repo("p2-6-cite");
    write_file(&repo, "src/a.rs", b"pub fn critical_guard() {}\n");
    write_file(
        &repo,
        "tests/ml.rs",
        b"#[cfg_attr(\n    all(),\n    ignore\n)]\n#[test]\nfn test_ml_ignored() { critical_guard(); }\n",
    );
    write_file(
        &repo,
        "tests/nul_byte.rs",
        b"// comment \x00\n#[ignore]\n#[test]\nfn test_nul_blind() { critical_guard(); }\n",
    );
    write_file(
        &repo,
        "tests/ok.rs",
        b"#[test]\nfn test_ok() { critical_guard(); }\n",
    );
    commit_all(&repo);

    let tree = head_tree(&repo);
    write_file(
        &repo,
        ".chisel/good.json",
        format!(
            r#"{{"passed":true,"git_tree":"{tree}","tests":[{{"name":"test_ml_ignored","passed":true}},{{"name":"test_nul_blind","passed":true}},{{"name":"test_ok","passed":true}}]}}"#
        )
        .as_bytes(),
    );
    write_file(
        &repo,
        ".chisel/no_tree.json",
        br#"{"tests":[{"name":"test_ok","passed":true}]}"#,
    );
    write_file(
        &repo,
        ".chisel/empty_tree.json",
        br#"{"git_tree":"","tests":[{"name":"test_ok","passed":true}]}"#,
    );

    for (test_spec, msg) in [
        ("tests/ml.rs::test_ml_ignored", "multiline cfg_attr"),
        ("tests/nul_byte.rs::test_nul_blind", "NUL-byte comment"),
    ] {
        let out = run_chisel(
            &repo,
            &[
                "verify-citation",
                "--test",
                test_spec,
                "--target",
                "src/a.rs::critical_guard",
                "--receipt",
                ".chisel/good.json",
                "--json",
            ],
        );
        assert_eq!(out.status.code(), Some(1), "{msg} bypassed");
        assert_eq!(
            parse_stdout(&out)
                .get("checks")
                .and_then(|c| c.get("test_not_skipped"))
                .and_then(|v| v.as_bool()),
            Some(false),
            "{msg}"
        );
    }

    for rec in [".chisel/no_tree.json", ".chisel/empty_tree.json"] {
        let out = run_chisel(
            &repo,
            &[
                "verify-citation",
                "--test",
                "tests/ok.rs::test_ok",
                "--target",
                "src/a.rs::critical_guard",
                "--receipt",
                rec,
                "--json",
            ],
        );
        assert_eq!(out.status.code(), Some(1), "{rec} bypassed Link 3");
        assert_eq!(
            parse_stdout(&out)
                .get("checks")
                .and_then(|c| c.get("live_executed_count"))
                .and_then(|v| v.as_i64()),
            Some(0)
        );
    }
    let _ = fs::remove_dir_all(&repo);
}

#[test]
fn ch_p2_7_mcp_never_panics_on_extreme_wait_and_timeout_inputs() {
    let repo = temp_repo("p2-7-panics");
    write_file(&repo, "src/lib.rs", b"pub fn a() -> i32 { 1 }\n");
    commit_all(&repo);

    let run_mcp = |input: &str, envs: &[(&str, &str)]| -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_chisel-mcp"));
        cmd.args(["--project-root", &repo.to_string_lossy()])
            .current_dir(&repo)
            .env_remove("CHISEL_PROJECT_DIR")
            .env_remove("CHISEL_STORAGE_DIR")
            .env_remove("CHISEL_JOB_TIME_LIMIT_SECS")
            .env_remove("CHISEL_MCP_WAIT_SECS")
            .env_remove("MEM_HARNESS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };

    let o1 = run_mcp(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n",
        &[("CHISEL_JOB_TIME_LIMIT_SECS", "18446744073709551615")],
    );
    assert_eq!(
        o1.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&o1.stderr)
    );

    let o2 = run_mcp(
        "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"stats\",\"arguments\":{}}}\n",
        &[("CHISEL_MCP_WAIT_SECS", "18446744073709551615")],
    );
    assert_eq!(
        o2.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&o2.stderr)
    );

    let o3 = run_mcp(
        "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"analyze\",\"arguments\":{\"waitSeconds\":1e300}}}\n",
        &[],
    );
    assert_eq!(
        o3.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&o3.stderr)
    );
    let _ = fs::remove_dir_all(&repo);
}
