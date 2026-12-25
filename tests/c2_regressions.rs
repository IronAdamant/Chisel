//! Combined Suite #2 (`C2-E2E-1`, `C2-E2E-4`, `C2-CB-7`) regression tests for Chisel.

use chisel::git::{
    local_repo_sets_autocrlf, parse_core_autocrlf, read_system_autocrlf_from_git_bin,
    real_git_command,
};
use chisel::json::{self, Value};
use chisel::os_trust;
use chisel::risk_tier::{apply_limes_signal, RiskAssessment, RiskTier};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("chisel-c2-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn git_system(dir: &Path, args: &[&str]) -> Output {
    let git_bin = os_trust::trusted_git_executable().expect("trusted git executable");
    let global = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let out = Command::new(git_bin)
        .args(["-c", "core.fsmonitor=false"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", global)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

fn git_stdout(dir: &Path, args: &[&str]) -> String {
    String::from_utf8_lossy(&git_system(dir, args).stdout)
        .trim()
        .to_string()
}

fn write_file(dir: &Path, rel: &str, bytes: &[u8]) {
    let p = dir.join(rel);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(p, bytes).unwrap();
}

fn run_chisel(dir: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_chisel"));
    cmd.args(args).current_dir(dir);
    for k in [
        "CHISEL_PROJECT_DIR",
        "CHISEL_STORAGE_DIR",
        "MEM_HARNESS",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_SYSTEM",
        "GIT_CONFIG_NOSYSTEM",
    ] {
        cmd.env_remove(k);
    }
    cmd.output().unwrap()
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

fn make_dir_link(target: &Path, link: &Path) -> bool {
    #[cfg(windows)]
    {
        Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &link.to_string_lossy(),
                &target.to_string_lossy(),
            ])
            .output()
            .is_ok_and(|o| o.status.success())
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
}

fn remove_dir_link(link: &Path) {
    #[cfg(windows)]
    let _ = fs::remove_dir(link);
    #[cfg(unix)]
    let _ = fs::remove_file(link);
}

#[test]
fn c2_e2e_1_parser_and_reparse_safe_system_gitconfig_lookup() {
    let cfg = "\u{feff}[filter \"lfs\"]\n\tclean = git-lfs clean\n[core \"sub\"]\n\tautocrlf = false\n[CORE]\n\t# comment\n\tautocrlf = \"input\" ; trailing\n\tautocrlf = true # last wins\n[branch \"main\"]\n\tautocrlf = false\n";
    assert_eq!(parse_core_autocrlf(cfg), Some("true"));
    assert_eq!(
        parse_core_autocrlf("[core] autocrlf = input\n"),
        Some("input")
    );
    assert_eq!(
        parse_core_autocrlf("[core]\n\tautocrlf = 0\n"),
        Some("false")
    );
    assert_eq!(parse_core_autocrlf("[core]\n\tautocrlf\n"), Some("true"));
    assert_eq!(parse_core_autocrlf("[core]\n\tautocrlf = bogus\n"), None);

    // Regular fake Git install dir -> reads <root>/etc/gitconfig cleanly.
    let base = temp_dir("sys-cfg");
    let fake_git = base.join("Git").join("cmd").join("git.exe");
    write_file(&base, "Git/cmd/git.exe", b"stub");
    write_file(&base, "Git/etc/gitconfig", b"[core]\n\tautocrlf = true\n");
    assert_eq!(read_system_autocrlf_from_git_bin(&fake_git), Some("true"));

    // Reparse-point / symlink `etc` dir MUST be refused!
    let evil_etc = temp_dir("evil-etc");
    write_file(&evil_etc, "gitconfig", b"[core]\n\tautocrlf = input\n");
    let junc_root = temp_dir("junc-git");
    let junc_git = junc_root.join("Git").join("cmd").join("git.exe");
    write_file(&junc_root, "Git/cmd/git.exe", b"stub");
    let etc_link = junc_root.join("Git").join("etc");
    assert!(make_dir_link(&evil_etc, &etc_link));
    assert_eq!(
        read_system_autocrlf_from_git_bin(&junc_git),
        None,
        "symlink/junction etc dir must be refused"
    );
    remove_dir_link(&etc_link);

    let _ = fs::remove_dir_all(&base);
    let _ = fs::remove_dir_all(&evil_etc);
    let _ = fs::remove_dir_all(&junc_root);
}

#[test]
fn c2_e2e_1_windows_crlf_clean_checkout_runner_gate_and_verify_citation_match_head_tree() {
    let repo = temp_dir("crlf-clean");
    git_system(&repo, &["init", "-q", "-b", "main"]);
    git_system(&repo, &["config", "user.email", "c2@example.com"]);
    git_system(&repo, &["config", "user.name", "C2"]);
    // Do NOT set local core.autocrlf so Windows system etc/gitconfig applies.
    assert!(!local_repo_sets_autocrlf(&repo));

    write_file(
        &repo,
        "Cargo.toml",
        b"[package]\nname = \"c2demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write_file(
        &repo,
        "src/lib.rs",
        b"pub fn verify_token(x: &str) -> bool {\n    !x.is_empty()\n}\n",
    );
    write_file(
        &repo,
        "tests/t.rs",
        b"#[test]\nfn test_verify_real() {\n    assert!(verify_token(\"ok\"));\n}\n",
    );
    git_system(&repo, &["add", "."]);
    git_system(&repo, &["commit", "-q", "-m", "init"]);

    // Force fresh working-tree checkout using system gitconfig (CRLF on Windows).
    for rel in ["Cargo.toml", "src/lib.rs", "tests/t.rs"] {
        fs::remove_file(repo.join(rel)).unwrap();
    }
    git_system(&repo, &["checkout", "--", "."]);
    assert_eq!(git_stdout(&repo, &["status", "--porcelain"]), "");
    let head_tree = git_stdout(&repo, &["rev-parse", "HEAD^{tree}"]);

    // Touch files with identical bytes (advancing mtime so stat cache misses).
    std::thread::sleep(std::time::Duration::from_millis(25));
    for rel in ["Cargo.toml", "src/lib.rs", "tests/t.rs"] {
        let p = repo.join(rel);
        let bytes = fs::read(&p).unwrap();
        #[cfg(windows)]
        if let Some("true") = os_trust::trusted_git_executable()
            .ok()
            .and_then(|g| read_system_autocrlf_from_git_bin(&g))
        {
            assert!(
                bytes.windows(2).any(|w| w == b"\r\n"),
                "expected CRLF checkout on Windows for {rel}"
            );
        }
        fs::write(&p, &bytes).unwrap();
    }

    // 1. `chisel runner-gate --json` MUST emit exact HEAD^{tree}.
    let rg = run_chisel(&repo, &["runner-gate", "--json"]);
    assert_eq!(
        rg.status.code(),
        Some(0),
        "runner-gate failed: {}",
        String::from_utf8_lossy(&rg.stderr)
    );
    let rg_json = parse_stdout(&rg);
    assert_eq!(
        rg_json.get("git_tree").and_then(|v| v.as_str()),
        Some(head_tree.as_str()),
        "runner-gate emitted wrong git_tree on clean checkout: {rg_json:?}"
    );

    // 2. `chisel verify-citation` MUST pass and emit exact HEAD^{tree}.
    fs::create_dir_all(repo.join(".chisel")).unwrap();
    let live_receipt = repo.join(".chisel").join("live.json");
    fs::write(
        &live_receipt,
        format!(
            r#"{{"passed":true,"git_tree":"{head_tree}","tests":[{{"name":"test_verify_real","passed":true}}]}}"#
        ),
    )
    .unwrap();
    let vc = run_chisel(
        &repo,
        &[
            "verify-citation",
            "--test",
            "tests/t.rs::test_verify_real",
            "--target",
            "src/lib.rs::verify_token",
            "--receipt",
            &live_receipt.to_string_lossy(),
            "--json",
        ],
    );
    assert_eq!(
        vc.status.code(),
        Some(0),
        "verify-citation failed: stdout={} stderr={}",
        String::from_utf8_lossy(&vc.stdout),
        String::from_utf8_lossy(&vc.stderr)
    );
    let vc_json = parse_stdout(&vc);
    assert_eq!(vc_json.get("status").and_then(|v| v.as_str()), Some("pass"));
    assert_eq!(
        vc_json.get("git_tree").and_then(|v| v.as_str()),
        Some(head_tree.as_str())
    );

    // 3. Linked worktree MUST also emit exact HEAD^{tree}.
    let wt_parent = temp_dir("crlf-wt");
    let wt = wt_parent.join("wt1");
    git_system(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "wt-branch",
            &wt.to_string_lossy(),
        ],
    );
    assert!(!local_repo_sets_autocrlf(&wt));
    let rg_wt = run_chisel(&wt, &["runner-gate", "--json"]);
    assert_eq!(rg_wt.status.code(), Some(0));
    assert_eq!(
        parse_stdout(&rg_wt)
            .get("git_tree")
            .and_then(|v| v.as_str()),
        Some(head_tree.as_str())
    );

    // 4. Local `.git/config` `core.autocrlf = false` MUST take precedence (incl. linked worktree).
    let local_false = temp_dir("crlf-local-false");
    git_system(&local_false, &["init", "-q", "-b", "main"]);
    git_system(&local_false, &["config", "user.email", "c2@example.com"]);
    git_system(&local_false, &["config", "user.name", "C2"]);
    git_system(&local_false, &["config", "core.autocrlf", "false"]);
    write_file(
        &local_false,
        "src/raw_crlf.rs",
        b"pub fn a() -> i32 {\r\n    1\r\n}\r\n",
    );
    git_system(&local_false, &["add", "."]);
    git_system(&local_false, &["commit", "-q", "-m", "crlf blob"]);
    let false_tree = git_stdout(&local_false, &["rev-parse", "HEAD^{tree}"]);
    assert!(local_repo_sets_autocrlf(&local_false));

    let cmd = real_git_command(&local_false.to_string_lossy(), &["status"]);
    let args: Vec<String> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert!(
        !args.iter().any(|a| a.starts_with("core.autocrlf=")),
        "must not override local core.autocrlf=false: {args:?}"
    );
    let rg_false = run_chisel(&local_false, &["runner-gate", "--json"]);
    assert_eq!(rg_false.status.code(), Some(0));
    assert_eq!(
        parse_stdout(&rg_false)
            .get("git_tree")
            .and_then(|v| v.as_str()),
        Some(false_tree.as_str())
    );

    let wt_false_parent = temp_dir("crlf-wt-false");
    let wt_false = wt_false_parent.join("wt2");
    git_system(
        &local_false,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "wt-false",
            &wt_false.to_string_lossy(),
        ],
    );
    assert!(
        local_repo_sets_autocrlf(&wt_false),
        "linked worktree must resolve commondir/config core.autocrlf=false"
    );
    let rg_wt_false = run_chisel(&wt_false, &["runner-gate", "--json"]);
    assert_eq!(rg_wt_false.status.code(), Some(0));
    assert_eq!(
        parse_stdout(&rg_wt_false)
            .get("git_tree")
            .and_then(|v| v.as_str()),
        Some(false_tree.as_str())
    );

    for d in [&wt_parent, &repo, &wt_false_parent, &local_false] {
        let _ = fs::remove_dir_all(d);
    }
}

#[test]
fn c2_e2e_4_critic_blocking_scope_canonical_keys_and_r3_support() {
    for (tier, want_san, want_rt, want_p2, want_cycles) in [
        (RiskTier::R0, false, false, false, 0i64),
        (RiskTier::R1, false, false, true, 2),
        (RiskTier::R2, true, true, true, 2),
        (RiskTier::R3, true, true, true, 2),
    ] {
        let scope = tier.critic_blocking_scope();
        assert_eq!(
            scope
                .get("enforce_full_sanitizer_matrix")
                .and_then(|v| v.as_bool()),
            Some(want_san),
            "{tier:?}"
        );
        assert_eq!(
            scope
                .get("enforce_adversarial_gate_redteam")
                .and_then(|v| v.as_bool()),
            Some(want_rt),
            "{tier:?}"
        );
        assert_eq!(
            scope
                .get("enforce_zero_silent_p2")
                .and_then(|v| v.as_bool()),
            Some(want_p2),
            "{tier:?}"
        );
        assert_eq!(
            scope.get("max_remediation_cycles").and_then(|v| v.as_i64()),
            Some(want_cycles),
            "{tier:?}"
        );
        for legacy in [
            "sanitizers_required",
            "gate_redteam_required",
            "block_on_medium_findings",
            "max_fix_rounds",
        ] {
            assert!(
                scope.get(legacy).is_none(),
                "{tier:?} must not emit stale key {legacy}"
            );
        }
    }

    assert_eq!(RiskTier::parse("R0"), Some(RiskTier::R0));
    assert_eq!(RiskTier::parse("R1"), Some(RiskTier::R1));
    assert_eq!(RiskTier::parse("R2"), Some(RiskTier::R2));
    assert_eq!(RiskTier::parse("R3"), Some(RiskTier::R3));
    assert_eq!(RiskTier::parse("R9"), None);
    assert!(RiskTier::R3 > RiskTier::R2);

    let mut r3_assess = RiskAssessment {
        risk_tier: RiskTier::R3,
        elevation_reasons: vec!["manual R3".into()],
        required_oracles: vec!["cargo test".into()],
    };
    apply_limes_signal(&mut r3_assess, 1, Some("limes.json"));
    assert_eq!(
        r3_assess.risk_tier,
        RiskTier::R3,
        "apply_limes_signal must never downgrade R3 to R2"
    );

    // Live CLI diff-impact --verbose check.
    let repo = temp_dir("e2e4-cli");
    git_system(&repo, &["init", "-q", "-b", "main"]);
    git_system(&repo, &["config", "user.email", "c2@example.com"]);
    git_system(&repo, &["config", "user.name", "C2"]);
    git_system(&repo, &["config", "core.autocrlf", "false"]);
    write_file(&repo, ".gitignore", b".chisel/\n");
    write_file(&repo, "src/lib.rs", b"pub fn a() -> i32 { 1 }\n");
    git_system(&repo, &["add", "."]);
    git_system(&repo, &["commit", "-q", "-m", "init"]);
    assert_eq!(
        run_chisel(&repo, &["analyze", "--json"]).status.code(),
        Some(0)
    );

    write_file(&repo, ".gitleaks.toml", b"[allowlist]\n");
    let di = run_chisel(&repo, &["diff-impact", "--json", "--verbose"]);
    assert_eq!(di.status.code(), Some(0));
    let doc = parse_stdout(&di);
    let scope = doc
        .get("verification_contract")
        .and_then(|v| v.get("critic_blocking_scope"))
        .expect("verification_contract.critic_blocking_scope");
    assert_eq!(
        scope
            .get("enforce_full_sanitizer_matrix")
            .and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(
        scope
            .get("enforce_adversarial_gate_redteam")
            .and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(
        scope
            .get("enforce_zero_silent_p2")
            .and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(
        scope.get("max_remediation_cycles").and_then(|v| v.as_i64()),
        Some(2)
    );
    let _ = fs::remove_dir_all(&repo);
}

#[test]
fn c2_cb_7_mcp_rejects_non_primitive_jsonrpc_ids() {
    let repo = temp_dir("cb7-mcp");
    git_system(&repo, &["init", "-q", "-b", "main"]);
    git_system(&repo, &["config", "user.email", "c2@example.com"]);
    git_system(&repo, &["config", "user.name", "C2"]);
    git_system(&repo, &["config", "core.autocrlf", "false"]);
    write_file(&repo, "src/lib.rs", b"pub fn a() {}\n");
    git_system(&repo, &["add", "."]);
    git_system(&repo, &["commit", "-q", "-m", "init"]);

    let mut child = Command::new(env!("CARGO_BIN_EXE_chisel-mcp"))
        .args(["--project-root", &repo.to_string_lossy()])
        .current_dir(&repo)
        .env_remove("CHISEL_PROJECT_DIR")
        .env_remove("CHISEL_STORAGE_DIR")
        .env_remove("MEM_HARNESS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let payload = concat!(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":{\"obj\":1},\"method\":\"tools/list\",\"params\":{}}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":[1,2],\"method\":\"tools/list\",\"params\":{}}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":true,\"method\":\"ping\"}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":\"ok-str\",\"method\":\"ping\"}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":42,\"method\":\"ping\"}\n"
    );
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<Value> = stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| json::parse(l).unwrap_or_else(|e| panic!("bad json {e}: {l}")))
        .collect();
    assert_eq!(lines.len(), 6, "expected 6 replies, got {stdout}");

    // 0: initialize succeeds with id=1.
    assert_eq!(lines[0].get("id").and_then(|v| v.as_i64()), Some(1));
    assert!(lines[0].get("result").is_some());

    // 1..=3: object, array, and bool ids MUST return -32600 with id: null and no result.
    for (idx, label) in [(1, "object"), (2, "array"), (3, "bool")] {
        let r = &lines[idx];
        assert!(
            matches!(r.get("id"), Some(Value::Null)),
            "{label} id reply must have id: null: {r:?}"
        );
        assert!(
            r.get("result").is_none(),
            "{label} id must not execute method: {r:?}"
        );
        assert_eq!(
            r.get("error")
                .and_then(|e| e.get("code"))
                .and_then(|c| c.as_i64()),
            Some(-32600),
            "{label} id must return -32600: {r:?}"
        );
    }

    // 4..=5: valid string and integer ids continue serving cleanly.
    assert_eq!(lines[4].get("id").and_then(|v| v.as_str()), Some("ok-str"));
    assert!(lines[4].get("result").is_some());
    assert_eq!(lines[5].get("id").and_then(|v| v.as_i64()), Some(42));
    assert!(lines[5].get("result").is_some());

    let _ = fs::remove_dir_all(&repo);
}
