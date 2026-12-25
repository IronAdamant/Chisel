//! Integration tests for Chisel Law G5 (`verify-citation`, `bijection-diff`),
//! Law G6 (`check-presence` across Rust/Python/JS/PowerShell), and Idea 2.2 Limes `R2` hook.

use chisel::json::{self, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_repo(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("chisel-g5g6-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["config", "user.email", "test@example.com"]);
    git(&dir, &["config", "user.name", "Test"]);
    git(&dir, &["config", "core.autocrlf", "false"]);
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
fn law_g5_verify_citation_enforces_all_three_links_and_writes_receipt() {
    let repo = temp_repo("citation");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::create_dir_all(repo.join("tests")).unwrap();
    fs::write(
        repo.join("src/auth.rs"),
        "pub fn verify_token(x: &str) -> bool { !x.is_empty() }\n",
    )
    .unwrap();
    fs::write(
        repo.join("tests/auth_test.rs"),
        r#"
#[test]
fn test_verify_real() {
    assert!(verify_token("abc"));
}

#[ignore]
#[test]
fn test_verify_skipped() {
    assert!(verify_token("abc"));
}

#[test]
fn test_comment_decoy_only() {
    // verify_token("fake")
    let _msg = "verify_token()";
    assert_eq!(2 + 2, 4);
}
"#,
    )
    .unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);

    let tree_out = Command::new("git")
        .args(["rev-parse", "HEAD^{tree}"])
        .current_dir(&repo)
        .output()
        .unwrap();
    let head_tree = String::from_utf8_lossy(&tree_out.stdout).trim().to_string();
    fs::create_dir_all(repo.join(".chisel")).unwrap();
    let receipt = repo.join(".chisel").join("live-receipt.json");
    fs::write(
        &receipt,
        format!(
            r#"{{"passed":true,"git_tree":"{head_tree}","tests":[{{"name":"test_verify_real","passed":true}},{{"name":"test_comment_decoy_only","passed":true}}]}}"#
        ),
    )
    .unwrap();

    // 1. All 3 links hold -> pass + writes git-tree-stamped receipt!
    let pass_out = run_chisel(
        &repo,
        &[
            "verify-citation",
            "--test",
            "tests/auth_test.rs::test_verify_real",
            "--target",
            "src/auth.rs::verify_token",
            "--receipt",
            &receipt.to_string_lossy(),
            "--json",
        ],
    );
    assert_eq!(pass_out.status.code(), Some(0));
    let pj = parse_stdout(&pass_out);
    assert_eq!(pj.get("status").and_then(|v| v.as_str()), Some("pass"));
    assert_eq!(
        pj.get("checks")
            .and_then(|c| c.get("live_executed_count"))
            .and_then(|v| v.as_i64()),
        Some(1)
    );
    let written = pj.get("receipt_path").and_then(|v| v.as_str()).unwrap();
    assert!(repo.join(written).is_file());
    assert!(pj.get("git_tree").and_then(|v| v.as_str()).is_some());

    // 2. Link 1 fail: #[ignore] skipped test.
    let skip_out = run_chisel(
        &repo,
        &[
            "verify-citation",
            "--citation",
            "tests/auth_test.rs::test_verify_skipped -> src/auth.rs::verify_token",
            "--receipt",
            &receipt.to_string_lossy(),
            "--json",
        ],
    );
    assert_eq!(skip_out.status.code(), Some(1));
    assert_eq!(
        parse_stdout(&skip_out)
            .get("checks")
            .and_then(|c| c.get("test_not_skipped"))
            .and_then(|v| v.as_bool()),
        Some(false)
    );

    // 3. Link 2 fail: comment/string decoy does NOT satisfy invokes_target_symbol.
    let decoy_out = run_chisel(
        &repo,
        &[
            "verify-citation",
            "--test",
            "tests/auth_test.rs::test_comment_decoy_only",
            "--target",
            "src/auth.rs::verify_token",
            "--receipt",
            &receipt.to_string_lossy(),
            "--json",
        ],
    );
    assert_eq!(decoy_out.status.code(), Some(1));
    assert_eq!(
        parse_stdout(&decoy_out)
            .get("checks")
            .and_then(|c| c.get("invokes_target_symbol"))
            .and_then(|v| v.as_bool()),
        Some(false)
    );

    // 4. Link 3 fail: zero-executed receipt OR stale git_tree receipt fails closed.
    let zero_receipt = repo.join("zero-receipt.json");
    fs::write(&zero_receipt, r#"{"passed":true,"executed_count":0}"#).unwrap();
    let zero_out = run_chisel(
        &repo,
        &[
            "verify-citation",
            "--test",
            "tests/auth_test.rs::test_verify_real",
            "--target",
            "src/auth.rs::verify_token",
            "--receipt",
            &zero_receipt.to_string_lossy(),
            "--json",
        ],
    );
    assert_eq!(zero_out.status.code(), Some(1));

    let stale_receipt = repo.join("stale-receipt.json");
    fs::write(
        &stale_receipt,
        r#"{"passed":true,"git_tree":"0000000000000000000000000000000000000000","tests":[{"name":"test_verify_real","passed":true}]}"#,
    )
    .unwrap();
    let stale_out = run_chisel(
        &repo,
        &[
            "verify-citation",
            "--test",
            "tests/auth_test.rs::test_verify_real",
            "--target",
            "src/auth.rs::verify_token",
            "--receipt",
            &stale_receipt.to_string_lossy(),
            "--json",
        ],
    );
    assert_eq!(stale_out.status.code(), Some(1));

    let _ = fs::remove_dir_all(&repo);
}

#[test]
fn law_g5_bijection_diff_detects_cross_language_match_and_drift() {
    let repo = temp_repo("bijection");
    let ref_h = repo.join("protocol.h");
    let ok_rs = repo.join("protocol_ok.rs");
    let drift_rs = repo.join("protocol_drift.rs");

    fs::write(
        &ref_h,
        r#"
#define MAX_PACKET 0x1000
#define MASK_BITS (1 << 4)
enum StatusCode {
    STATUS_OK = 0,
    STATUS_ERR = 1,
    STATUS_TIMEOUT = 2
};
void reset(State *s) {
    s->retries = 0;
}
"#,
    )
    .unwrap();
    fs::write(
        &ok_rs,
        r#"
pub const MAX_PACKET: usize = 4096;
pub const MASK_BITS: u32 = 16;
pub enum StatusCode {
    StatusOk = 0,
    StatusErr = 1,
    StatusTimeout = 2,
}
impl State {
    pub fn reset(&mut self) {
        self.retries = 0;
    }
}
"#,
    )
    .unwrap();
    fs::write(
        &drift_rs,
        r#"
pub const MAX_PACKET: usize = 4095;
pub const MASK_BITS: u32 = 16;
pub enum StatusCode {
    StatusOk = 0,
    StatusErr = 1,
    StatusExtra = 9,
}
impl State {
    pub fn reset(&mut self) {
        self.retries = 0;
    }
}
"#,
    )
    .unwrap();

    let m = run_chisel(
        &repo,
        &[
            "bijection-diff",
            "--ref",
            &ref_h.to_string_lossy(),
            "--target",
            &ok_rs.to_string_lossy(),
            "--normalize-names",
            "--json",
        ],
    );
    assert_eq!(
        m.status.code(),
        Some(0),
        "stdout={}",
        String::from_utf8_lossy(&m.stdout)
    );
    let mj = parse_stdout(&m);
    assert_eq!(mj.get("status").and_then(|v| v.as_str()), Some("match"));
    assert_eq!(mj.get("matched_count").and_then(|v| v.as_i64()), Some(6));

    let d = run_chisel(
        &repo,
        &[
            "bijection-diff",
            "--ref",
            &ref_h.to_string_lossy(),
            "--target",
            &drift_rs.to_string_lossy(),
            "--normalize-names",
            "--json",
        ],
    );
    assert_eq!(d.status.code(), Some(1));
    let dj = parse_stdout(&d);
    assert_eq!(dj.get("status").and_then(|v| v.as_str()), Some("drift"));
    assert_eq!(
        dj.get("value_mismatches")
            .and_then(|v| v.as_array())
            .map(|a| a.len()),
        Some(1)
    );
    assert_eq!(
        dj.get("missing_in_target")
            .and_then(|v| v.as_array())
            .map(|a| a.len()),
        Some(1)
    );
    assert_eq!(
        dj.get("extra_in_target")
            .and_then(|v| v.as_array())
            .map(|a| a.len()),
        Some(1)
    );

    let _ = fs::remove_dir_all(&repo);
}

#[test]
fn law_g6_check_presence_ignores_polyglot_comment_and_string_decoys() {
    let repo = temp_repo("presence");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(
        repo.join("src/decoys.rs"),
        "/* outer /* validate_token() */ still comment */\nlet s = r#\"validate_token()\"#;\n// validate_token()\n",
    )
    .unwrap();
    fs::write(
        repo.join("src/decoys.py"),
        "\"\"\"validate_token()\"\"\"\nx = 'validate_token()'\n# validate_token()\n",
    )
    .unwrap();
    fs::write(
        repo.join("src/decoys.ps1"),
        "<# validate_token() #>\n$s = \"validate_token()\"\n",
    )
    .unwrap();
    fs::write(
        repo.join("src/real.rs"),
        "pub fn run() { validate_token(); }\n",
    )
    .unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);

    // Decoys only -> MUST fail in code-only mode and report comment_or_string_decoys_ignored > 0.
    let fail = run_chisel(
        &repo,
        &[
            "check-presence",
            "--files",
            "src/decoys.rs",
            "src/decoys.py",
            "src/decoys.ps1",
            "--require",
            "validate_token",
            "--mode",
            "code-only",
            "--json",
        ],
    );
    assert_eq!(fail.status.code(), Some(1));
    let fj = parse_stdout(&fail);
    assert_eq!(fj.get("status").and_then(|v| v.as_str()), Some("fail"));
    assert!(
        fj.get("comment_or_string_decoys_ignored")
            .and_then(|v| v.as_i64())
            .unwrap_or(0)
            >= 6
    );

    // code-and-strings finds string literals (e.g. CLI flags) while still ignoring comments.
    let str_ok = run_chisel(
        &repo,
        &[
            "check-presence",
            "--files",
            "src/decoys.ps1",
            "--require",
            "validate_token",
            "--mode",
            "code-and-strings",
            "--json",
        ],
    );
    assert_eq!(str_ok.status.code(), Some(0));

    // Real executable call passes in code-only mode.
    let ok = run_chisel(
        &repo,
        &[
            "check-presence",
            "--files",
            "src/real.rs",
            "--require",
            "validate_token",
            "--mode",
            "code-only",
            "--json",
        ],
    );
    assert_eq!(ok.status.code(), Some(0));
    let oj = parse_stdout(&ok);
    assert_eq!(oj.get("status").and_then(|v| v.as_str()), Some("pass"));

    let _ = fs::remove_dir_all(&repo);
}

#[test]
fn limes_r2_hook_elevates_risk_tier_via_flag_and_receipt() {
    let repo = temp_repo("limes-r2");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(
        repo.join("src/lib.rs"),
        "pub fn pure_add(a: i32, b: i32) -> i32 { a + b }\n",
    )
    .unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    let _ = run_chisel(&repo, &["warm", "--json"]);

    // Make a trivial doc/comment or small edit in src/lib.rs (baseline R0 or R1, NOT R2).
    fs::write(
        repo.join("src/lib.rs"),
        "pub fn pure_add(a: i32, b: i32) -> i32 { a + b + 0 }\n",
    )
    .unwrap();

    let base = run_chisel(&repo, &["diff-impact", "--json"]);
    assert_eq!(base.status.code(), Some(0));
    let bj = parse_stdout(&base);
    assert_ne!(bj.get("risk_tier").and_then(|v| v.as_str()), Some("R2"));

    // 1. Direct --tcb-added-in-diff 1 elevates to R2.
    let by_flag = run_chisel(
        &repo,
        &["diff-impact", "--tcb-added-in-diff", "1", "--json"],
    );
    assert_eq!(by_flag.status.code(), Some(0));
    let fj = parse_stdout(&by_flag);
    assert_eq!(fj.get("risk_tier").and_then(|v| v.as_str()), Some("R2"));

    // 2. --limes-receipt pointing to a Limes diff receipt JSON with summary.added_in_diff > 0 elevates to R2.
    let limes_file = repo.join("limes-diff.json");
    fs::write(
        &limes_file,
        r#"{"summary":{"added_in_diff":2,"removed_in_diff":0}}"#,
    )
    .unwrap();
    let by_receipt = run_chisel(
        &repo,
        &[
            "diff-impact",
            "--limes-receipt",
            &limes_file.to_string_lossy(),
            "--json",
        ],
    );
    assert_eq!(by_receipt.status.code(), Some(0));
    let rj = parse_stdout(&by_receipt);
    assert_eq!(rj.get("risk_tier").and_then(|v| v.as_str()), Some("R2"));

    let _ = fs::remove_dir_all(&repo);
}
