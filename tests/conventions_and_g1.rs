//! Integration tests for Chisel's 4 Shared Standalone Conventions, Field Review P0
//! cold-start fix, and Law G1 (`suppress-scan` + `runner-gate`).

use chisel::json::{self, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_repo(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("chisel-g1-{label}-{}-{n}", std::process::id()));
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

fn parse_stdout(out: &Output) -> Value {
    let s = String::from_utf8_lossy(&out.stdout);
    json::parse(s.trim()).unwrap_or_else(|e| {
        panic!(
            "bad json ({e}): stdout={s:?} stderr={:?}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

fn mcp_text(resp: &Value) -> &str {
    resp.get("result")
        .and_then(|r| r.get("content"))
        .and_then(|c| c.as_array())
        .and_then(|a| a.first())
        .and_then(|b| b.get("text"))
        .and_then(|v| v.as_str())
        .unwrap()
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
fn shared_conventions_home_refusal_warm_ready_health_and_compact() {
    let repo = temp_repo("conventions");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::create_dir_all(repo.join("tests")).unwrap();
    fs::write(
        repo.join("src/lib.rs"),
        "pub fn alpha(x: i32) -> i32 { x + 1 }\n",
    )
    .unwrap();
    fs::write(
        repo.join("tests/it.rs"),
        "#[test]\nfn test_alpha() { assert_eq!(alpha(1), 2); }\n",
    )
    .unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);

    let before = parse_stdout(&run_chisel(&repo, &["ready", "--json"]));
    assert_eq!(
        before.get("health").and_then(|v| v.as_str()),
        Some("UNINDEXED")
    );

    let w1 = parse_stdout(&run_chisel(&repo, &["--warm", "--json"]));
    assert_eq!(w1.get("health").and_then(|v| v.as_str()), Some("READY"));
    assert_eq!(
        w1.get("operation").and_then(|v| v.as_str()),
        Some("analyze")
    );

    let w2 = parse_stdout(&run_chisel(&repo, &["warm", "--json"]));
    assert_eq!(w2.get("incremental").and_then(|v| v.as_bool()), Some(true));

    let after = parse_stdout(&run_chisel(&repo, &["ready", "--json"]));
    assert_eq!(after.get("health").and_then(|v| v.as_str()), Some("READY"));

    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap();
    let ref_json = parse_stdout(&run_chisel(
        &repo,
        &["ready", "--project-root", &home, "--json"],
    ));
    assert_eq!(
        ref_json.get("health").and_then(|v| v.as_str()),
        Some("ERROR")
    );
    assert_eq!(ref_json.get("ready").and_then(|v| v.as_bool()), Some(false));
    assert_ne!(
        run_chisel(&repo, &["warm", "--project-root", &home, "--json"])
            .status
            .code(),
        Some(0)
    );

    for idx in 0..40 {
        fs::write(
            repo.join(format!("src/module_long_filename_{idx:03}.rs")),
            format!("pub fn long_fn_{idx:03}(val: i32) -> i32 {{ val + {idx} }}\n"),
        )
        .unwrap();
    }
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "add modules"]);
    let _ = run_chisel(&repo, &["warm", "--json"]);

    let resps = mcp_roundtrip(
        &repo,
        &[
            mcp_call(1, "stats", vec![("project_root", Value::String(home))]),
            mcp_call(2, "risk_map", vec![]),
            mcp_call(3, "risk_map", vec![("verbose", Value::Bool(true))]),
        ],
    );
    assert_eq!(
        resps[0]
            .get("result")
            .and_then(|r| r.get("isError"))
            .and_then(|v| v.as_bool()),
        Some(true)
    );
    let compact_len = mcp_text(&resps[1]).len();
    let verbose_len = mcp_text(&resps[2]).len();
    assert!(
        compact_len <= 4096,
        "compact MCP output exceeded 4KB: {compact_len}"
    );
    assert!(verbose_len > compact_len);

    let _ = fs::remove_dir_all(&repo);
}

#[test]
fn law_g1_suppress_scan_corpus_headers_sgconfig_blanket_eslint_and_self_test() {
    let repo = temp_repo("suppress");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::create_dir_all(repo.join("include")).unwrap();
    fs::create_dir_all(repo.join("tests")).unwrap();
    fs::create_dir_all(repo.join("rule-tests")).unwrap();
    fs::write(repo.join("sgconfig.yml"), "testConfigs:\n  - rule-tests\n").unwrap();
    fs::write(
        repo.join("rule-tests/demo.yml"),
        "id: demo\ninvalid:\n  - '// ast-grep-ignore'\n",
    )
    .unwrap();
    fs::write(
        repo.join("src/lib.rs"),
        "#[allow(dead_code, reason = \"public API entry\")]\npub fn ok() -> i32 { 1 }\n",
    )
    .unwrap();
    fs::write(
        repo.join("src/ok.ts"),
        "// eslint-disable-next-line no-console -- why: CLI output\nconsole.log(1);\n",
    )
    .unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "clean base"]);

    let clean = run_chisel(&repo, &["suppress-scan", "--corpus", "--json"]);
    assert_eq!(clean.status.code(), Some(0));
    let clean_json = parse_stdout(&clean);
    assert_eq!(
        clean_json.get("status").and_then(|v| v.as_str()),
        Some("pass")
    );
    assert_eq!(
        clean_json
            .get("denominator")
            .and_then(|d| d.get("headers_included"))
            .and_then(|v| v.as_bool()),
        Some(true)
    );

    let st = run_chisel(&repo, &["suppress-scan", "--self-test", "--json"]);
    assert_eq!(st.status.code(), Some(0));
    assert_eq!(
        parse_stdout(&st)
            .get("detected_negative_control")
            .and_then(|v| v.as_bool()),
        Some(true)
    );

    // Blanket eslint-disable-next-line without a rule ID MUST fail closed!
    fs::write(
        repo.join("src/blanket.ts"),
        "// eslint-disable-next-line -- why: blanket\nexport const x = 1;\n",
    )
    .unwrap();
    fs::write(
        repo.join("include/secret.hpp"),
        "// ast-grep-ignore: bypass\ninline int x() { return 1; }\n",
    )
    .unwrap();
    fs::write(
        repo.join("tests/skipped.rs"),
        "#[ignore]\n#[test]\nfn t() {}\n",
    )
    .unwrap();

    let dirty = run_chisel(&repo, &["suppress-scan", "--corpus", "--json"]);
    assert_eq!(dirty.status.code(), Some(1));
    let dj = parse_stdout(&dirty);
    let viols = dj.get("violations").and_then(|v| v.as_array()).unwrap();
    for want in ["src/blanket.ts", "include/secret.hpp", "tests/skipped.rs"] {
        assert!(
            viols
                .iter()
                .any(|v| v.get("file").and_then(|x| x.as_str()) == Some(want)),
            "expected violation for {want}, got: {viols:?}"
        );
    }

    assert_eq!(
        run_chisel(&repo, &["suppress-scan", "--allowlist", "evil.json"])
            .status
            .code(),
        Some(2)
    );

    let _ = fs::remove_dir_all(&repo);
}

#[test]
fn law_g1_runner_gate_zero_runners_denominator_and_hostile_patterns() {
    let repo = temp_repo("runner-gate");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join("src/lib.rs"), "pub fn ok() -> i32 { 1 }\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "code only"]);

    // Repo with tracked code files and 0 runners MUST report scanned_files > 0 (Law G4)
    // and runners_scanned == 0 so Adsertio accepts the passing receipt.
    let no_runners = run_chisel(&repo, &["runner-gate", "--corpus", "--json"]);
    assert_eq!(no_runners.status.code(), Some(0));
    let nrj = parse_stdout(&no_runners);
    assert_eq!(nrj.get("status").and_then(|v| v.as_str()), Some("pass"));
    assert_eq!(nrj.get("scanned_files").and_then(|v| v.as_i64()), Some(1));
    assert_eq!(nrj.get("runners_scanned").and_then(|v| v.as_i64()), Some(0));

    // Clean default-ON runner with slow optional fuzz lane passes.
    fs::create_dir_all(repo.join("scripts/tests")).unwrap();
    fs::create_dir_all(repo.join("scripts/build")).unwrap();
    fs::write(
        repo.join("scripts/tests/test-all.sh"),
        "#!/usr/bin/env bash\nset -euo pipefail\ncargo clippy -- -D warnings\nif [[ \"${WITH_FUZZ:-0}\" == \"1\" ]]; then\n  cargo fuzz run target\nfi\n",
    )
    .unwrap();
    let clean = run_chisel(&repo, &["runner-gate", "--corpus", "--json"]);
    assert_eq!(clean.status.code(), Some(0));

    // Hostile default-off audit toggle, CLI waiver, and Law G4 shadow-copy+patch fail closed.
    fs::write(
        repo.join("scripts/tests/test-audit.sh"),
        "#!/usr/bin/env bash\nWITH_DEEP_AUDIT=0\ncargo test --skip-audit --no-strict\n",
    )
    .unwrap();
    fs::write(
        repo.join("scripts/build/build-pkg.sh"),
        "#!/usr/bin/env bash\ncp -r src build/\nsed -i 's/foo/bar/g' build/src/lib.rs\n",
    )
    .unwrap();
    let bad = run_chisel(&repo, &["runner-gate", "--corpus", "--json"]);
    assert_eq!(bad.status.code(), Some(1));
    let bj = parse_stdout(&bad);
    let breakdown = bj
        .get("rule_breakdown")
        .and_then(|v| v.as_object())
        .unwrap();
    assert!(breakdown
        .iter()
        .any(|(k, _)| k.as_str() == "law-g1.default-off-opt-in-gate"));
    assert!(breakdown
        .iter()
        .any(|(k, _)| k.as_str() == "law-g1.cli-waiver-backdoor"));
    assert!(breakdown
        .iter()
        .any(|(k, _)| k.as_str() == "law-g4.shadow-copy-patch"));

    git(&repo, &["add", "scripts/tests/test-audit.sh"]);
    let staged = run_chisel(&repo, &["runner-gate", "--staged", "--json"]);
    assert_eq!(staged.status.code(), Some(1));

    let _ = fs::remove_dir_all(&repo);
}
