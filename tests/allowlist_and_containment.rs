//! Integration tests for Law G2 signed `.sigillum/allowlist.json` (valid, drifted,
//! unused, self-asserted field rejection, shared cross-tool coexistence) and MCP/CLI
//! repository & `.chisel/` path-containment enforcement.

use chisel::json::{self, Value};
use chisel::os_trust;
use chisel::runner_gate;
use chisel::suppress::corpus;
use chisel::velum::stamp::{hash as stamp_hash, Scheme};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("chisel-g2-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn temp_repo(label: &str) -> PathBuf {
    let dir = temp_dir(label);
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

fn run_chisel_env(dir: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_chisel"));
    cmd.args(args)
        .current_dir(dir)
        .env_remove("CHISEL_PROJECT_DIR")
        .env_remove("CHISEL_STORAGE_DIR")
        .env_remove("MEM_HARNESS");
    for (k, v) in envs {
        cmd.env(k, v);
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

fn sign_allowlist(home: &Path, key_path: &Path, allowlist_path: &Path) {
    let _ = fs::remove_file(allowlist_path.with_extension("json.sig"));
    let sign = Command::new("ssh-keygen")
        .args([
            "-Y",
            "sign",
            "-f",
            &key_path.to_string_lossy(),
            "-n",
            "sigillum-allowlist",
            &allowlist_path.to_string_lossy(),
        ])
        .env("HOME", home)
        .env("USERPROFILE", home)
        .output()
        .unwrap();
    assert!(
        sign.status.success(),
        "sign failed: {}",
        String::from_utf8_lossy(&sign.stderr)
    );
}

fn mcp_roundtrip(dir: &Path, requests: &[Value]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_chisel"))
        .args(["serve-mcp", "--project-root", &dir.to_string_lossy()])
        .current_dir(dir)
        .env_remove("CHISEL_PROJECT_DIR")
        .env_remove("MEM_HARNESS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = child.stdin.as_mut().unwrap();
        for req in requests {
            writeln!(stdin, "{}", json::to_string(req).unwrap()).unwrap();
        }
    }
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "serve-mcp failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| json::parse(l).unwrap())
        .collect()
}

fn mcp_call(id: i64, name: &str, args: Vec<(&str, Value)>) -> Value {
    let pairs = args.into_iter().map(|(k, v)| (k.into(), v)).collect();
    Value::object(vec![
        ("jsonrpc".into(), Value::String("2.0".into())),
        ("id".into(), Value::Int(id)),
        ("method".into(), Value::String("tools/call".into())),
        (
            "params".into(),
            Value::object(vec![
                ("name".into(), Value::String(name.into())),
                ("arguments".into(), Value::object(pairs)),
            ]),
        ),
    ])
}

#[test]
fn law_g2_signed_allowlist_valid_drifted_unused_shared_and_self_asserted_rejected() {
    let repo = temp_repo("allowlist");
    let home = temp_dir("home");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::create_dir_all(repo.join(".sigillum")).unwrap();
    let target_line = "// ast-grep-ignore: legacy-ffi";
    let unsafe_line = "pub unsafe fn raw_ptr() -> usize { 0 }";
    fs::write(
        repo.join("src/ffi.rs"),
        format!("{target_line}\n{unsafe_line}\n"),
    )
    .unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);

    let line_hash = stamp_hash(target_line.as_bytes(), Scheme::C1)
        .unwrap()
        .to_string();
    let limes_hash = stamp_hash(unsafe_line.as_bytes(), Scheme::C1)
        .unwrap()
        .to_string();
    let al_path = repo.join(".sigillum/allowlist.json");

    // 1. Self-asserted unknown field `approvedBy` rejected.
    fs::write(
        &al_path,
        format!(
            r#"{{"schema_version":1,"entries":[{{"id":"EX-1","ruleId":"law-g1.pre-ast-inline-ignore","path":"src/ffi.rs","line":1,"lineSha256":"{line_hash}","reason":"ok","approvedBy":"agent"}}]}}"#
        ),
    )
    .unwrap();
    let r_schema = run_chisel_env(&repo, &["suppress-scan", "--corpus", "--json"], &[]);
    assert_eq!(r_schema.status.code(), Some(1));
    assert_eq!(
        parse_stdout(&r_schema)
            .get("allowlist_status")
            .and_then(|v| v.as_str()),
        Some("allowlist_unknown_field")
    );

    // 2. Unsigned non-empty allowlist fails closed (`sig_missing`).
    fs::write(
        &al_path,
        format!(
            r#"{{"schema_version":1,"entries":[{{"id":"EX-1","ruleId":"law-g1.pre-ast-inline-ignore","path":"src/ffi.rs","line":1,"lineSha256":"{line_hash}","reason":"audited FFI"}},{{"id":"TCB-1","ruleId":"limes.unsafe_fn","path":"src/ffi.rs","line":2,"lineSha256":"{limes_hash}","reason":"FFI entry"}}]}}"#
        ),
    )
    .unwrap();
    let r_unsigned = run_chisel_env(&repo, &["suppress-scan", "--corpus", "--json"], &[]);
    assert_eq!(r_unsigned.status.code(), Some(1));
    assert_eq!(
        parse_stdout(&r_unsigned)
            .get("allowlist_status")
            .and_then(|v| v.as_str()),
        Some("sig_missing")
    );

    let key_path = home.join("test_ed25519");
    let Ok(ssh_keygen) = os_trust::system_ssh_keygen() else {
        let _ = fs::remove_dir_all(&repo);
        let _ = fs::remove_dir_all(&home);
        return;
    };
    let kg = Command::new(&ssh_keygen)
        .args([
            "-q",
            "-t",
            "ed25519",
            "-N",
            "",
            "-f",
            &key_path.to_string_lossy(),
        ])
        .output()
        .unwrap();
    assert!(kg.status.success());
    let pub_key = fs::read_to_string(home.join("test_ed25519.pub")).unwrap();
    let signers_dir = home.join(".config/sigillum");
    fs::create_dir_all(&signers_dir).unwrap();
    let signers_file = signers_dir.join("allowed_signers");
    fs::write(
        &signers_file,
        format!("maintainer@example.com {}\n", pub_key.trim()),
    )
    .unwrap();
    sign_allowlist(&home, &key_path, &al_path);

    // 3a. MR1-4: Spoofing USERPROFILE/HOME on CLI MUST NOT trust attacker allowed_signers!
    let home_s = home.to_string_lossy().to_string();
    let env_home = [("HOME", home_s.as_str()), ("USERPROFILE", home_s.as_str())];
    let spoofed_sup = run_chisel_env(&repo, &["suppress-scan", "--corpus", "--json"], &env_home);
    assert_eq!(
        spoofed_sup.status.code(),
        Some(1),
        "MR1-4: USERPROFILE/HOME spoofing bypassed suppress-scan: {}",
        String::from_utf8_lossy(&spoofed_sup.stdout)
    );
    let spoofed_rg = run_chisel_env(&repo, &["runner-gate", "--corpus", "--json"], &env_home);
    assert_eq!(
        spoofed_rg.status.code(),
        Some(1),
        "MR1-4: USERPROFILE/HOME spoofing bypassed runner-gate: {}",
        String::from_utf8_lossy(&spoofed_rg.stdout)
    );

    // 3b. Signed shared allowlist (suppress-scan + Limes entry) with explicit trusted signers passes BOTH!
    let ok_sup = corpus::scan_corpus_with_signers(&repo, false, Some(&signers_file));
    assert!(ok_sup.passed(), "{:?}", ok_sup.violations);
    assert_eq!(ok_sup.allowlist_status, "verified");
    assert_eq!(ok_sup.exempted_count, 1);

    let ok_rg = runner_gate::run_runner_gate_with_signers(
        &repo,
        None,
        false,
        false,
        None,
        Some(&signers_file),
    );
    assert!(
        ok_rg.passed(),
        "runner-gate must not false-fail suppress-scan/Limes entries: {:?}",
        ok_rg.violations
    );

    // 4. Drifting line fails closed (`line_drifted`).
    fs::write(
        repo.join("src/ffi.rs"),
        format!("// ast-grep-ignore: tampered\n{unsafe_line}\n"),
    )
    .unwrap();
    let drifted = corpus::scan_corpus_with_signers(&repo, false, Some(&signers_file));
    assert!(!drifted.passed());
    assert_eq!(drifted.allowlist_status, "line_drifted");

    // 5. Unused/stale signed suppression entry fails closed.
    let clean_line = "// benign comment";
    fs::write(
        repo.join("src/ffi.rs"),
        format!("{clean_line}\n{unsafe_line}\n"),
    )
    .unwrap();
    let clean_hash = stamp_hash(clean_line.as_bytes(), Scheme::C1)
        .unwrap()
        .to_string();
    fs::write(
        &al_path,
        format!(
            r#"{{"schema_version":1,"entries":[{{"id":"EX-STALE","ruleId":"law-g1.pre-ast-inline-ignore","path":"src/ffi.rs","line":1,"lineSha256":"{clean_hash}","reason":"old"}}]}}"#
        ),
    )
    .unwrap();
    sign_allowlist(&home, &key_path, &al_path);
    let unused = corpus::scan_corpus_with_signers(&repo, false, Some(&signers_file));
    assert!(!unused.passed());
    assert_eq!(
        unused.unused_allowlist_entries,
        vec!["EX-STALE".to_string()]
    );

    let _ = fs::remove_dir_all(&repo);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn mcp_gate_tools_enforce_repo_read_and_chisel_receipt_write_containment() {
    let repo = temp_repo("contain");
    let outside = temp_dir("outside");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::create_dir_all(repo.join("tests")).unwrap();
    fs::write(repo.join("src/lib.rs"), "pub const LIMIT: usize = 10;\n").unwrap();
    fs::write(
        repo.join("tests/t.rs"),
        "#[test]\nfn test_limit() { assert_eq!(LIMIT, 10); }\n",
    )
    .unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    let _ = run_chisel_env(&repo, &["warm", "--json"], &[]);

    let secret_file = outside.join("secret.rs");
    fs::write(&secret_file, "pub const LIMIT: usize = 10;\n").unwrap();
    let evil_write = outside.join("pwned-receipt.json");
    let evil_rel_write = "../pwned-rel.json";
    let limes_outside = outside.join("limes.json");
    fs::write(&limes_outside, r#"{"summary":{"added_in_diff":1}}"#).unwrap();

    let secret_s = secret_file.to_string_lossy().to_string();
    let evil_write_s = evil_write.to_string_lossy().to_string();
    let limes_out_s = limes_outside.to_string_lossy().to_string();

    let resps = mcp_roundtrip(
        &repo,
        &[
            mcp_call(
                1,
                "runner_gate",
                vec![("write_receipt", Value::String(evil_write_s.clone()))],
            ),
            mcp_call(
                2,
                "runner_gate",
                vec![("write_receipt", Value::String(evil_rel_write.into()))],
            ),
            mcp_call(
                3,
                "verify_citation",
                vec![
                    ("test_file", Value::String("tests/t.rs".into())),
                    ("test_symbol", Value::String("test_limit".into())),
                    ("target_file", Value::String("src/lib.rs".into())),
                    ("target_symbol", Value::String("LIMIT".into())),
                    ("write_receipt", Value::String(evil_write_s)),
                ],
            ),
            mcp_call(
                4,
                "bijection_diff",
                vec![
                    ("ref_path", Value::String(secret_s.clone())),
                    ("target_path", Value::String("src/lib.rs".into())),
                ],
            ),
            mcp_call(
                5,
                "diff_impact",
                vec![("limes_receipt", Value::String(limes_out_s))],
            ),
            mcp_call(
                6,
                "check_presence",
                vec![
                    ("files", Value::Array(vec![Value::String(secret_s)])),
                    ("require", Value::Array(vec![Value::String("LIMIT".into())])),
                ],
            ),
        ],
    );

    // Calls 1..5 MUST fail closed with isError == true; NO file created outside .chisel/!
    for (idx, resp) in resps.iter().enumerate().take(5) {
        assert_eq!(
            resp.get("result")
                .and_then(|r| r.get("isError"))
                .and_then(|v| v.as_bool()),
            Some(true),
            "call {} should fail closed: {:?}",
            idx + 1,
            resp
        );
    }
    assert!(!evil_write.exists(), "must never write outside .chisel/");
    assert!(
        !repo.join(evil_rel_write).exists(),
        "must never write via .. traversal"
    );

    // Call 6 (`check_presence`) fails closed with status == "fail" and skipped_file_count == 1.
    let pres_txt = resps[5]
        .get("result")
        .and_then(|r| r.get("content"))
        .and_then(|c| c.as_array())
        .and_then(|a| a.first())
        .and_then(|b| b.get("text"))
        .and_then(|v| v.as_str())
        .unwrap();
    let pres_doc = json::parse(pres_txt).unwrap();
    let pres_res = pres_doc.get("result").unwrap();
    assert_eq!(
        pres_res.get("status").and_then(|v| v.as_str()),
        Some("fail")
    );
    assert_eq!(
        pres_res
            .get("denominator")
            .and_then(|d| d.get("skipped_file_count"))
            .and_then(|v| v.as_i64()),
        Some(1)
    );

    let _ = fs::remove_dir_all(&repo);
    let _ = fs::remove_dir_all(&outside);
}
