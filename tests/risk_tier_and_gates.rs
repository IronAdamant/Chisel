//! Wave 2F (Chisel v0.28.0) risk-tier, gate-check, warning-ceiling, and doc-parity tests:
//! - 2.8.1: Contract 5 R0/R1/R2 risk-tier, verification_contract, #107 gitleaks, #103 warning ceiling
//! - IDEA-12 C1: diff-scoped raw-text suppression guard
//! - Bonus #18 / #190: README/catalog doc parity, Mem-Harness disabled-tool preservation, zero deps

use chisel::gate_checks::{count_compiler_warnings, evaluate_warning_ceiling};
use chisel::json::{self, Value};
use chisel::risk_tier::{assess_diff, assess_file, FileRiskInput, RiskTier};
use chisel::schemas::{READ_ONLY, TOOL_NAMES};
use chisel::suppress::{scan_diff, Kind};
use chisel::tool_groups::{ToolFilter, GROUPS};
use std::collections::BTreeMap;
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
        "chisel-rt-{name}-{t}-{}",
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
fn risk_tier_rules_r0_r1_r2_and_false_positive_guards() {
    let none: Vec<String> = Vec::new();
    fn input<'a>(
        path: &'a str,
        score: f64,
        scc: bool,
        rem: usize,
        lines: &'a [String],
    ) -> FileRiskInput<'a> {
        FileRiskInput {
            path,
            risk_score: score,
            in_import_cycle: scc,
            removed_public_with_callers: rem,
            modified_public_with_callers: 0,
            added_lines: lines,
        }
    }

    // Non-critical paths including token/lock/sign/wire/sigillum MUST NOT false-positive to R2.
    for safe in [
        "src/author.rs",
        "src/design.rs",
        "src/clock.rs",
        "src/block.rs",
        "src/token.rs",
        "src/lock.rs",
        "src/sign.rs",
        "src/wire.rs",
        "src/sigillum.rs",
        "docs/notes.md",
    ] {
        let (tier, reasons) = assess_file(&input(safe, 0.10, false, 0, &none));
        assert_eq!(tier, RiskTier::R0, "{safe}: {reasons:?}");
    }

    // R1 rules: manifest, multi-file code diff, import cycle, and plain-named critic_blocking_scope.
    assert_eq!(
        assess_file(&input("Cargo.toml", 0.0, false, 0, &none)).0,
        RiskTier::R1
    );
    assert_eq!(
        assess_file(&input("src/leaf.rs", 0.0, true, 0, &none)).0,
        RiskTier::R1
    );
    let r1_diff = assess_diff(
        &[
            input("src/a.rs", 0.1, false, 0, &none),
            input("src/b.rs", 0.1, false, 0, &none),
        ],
        1,
        &[],
    );
    assert_eq!(r1_diff.risk_tier, RiskTier::R1);
    assert!(
        !r1_diff
            .required_oracles
            .iter()
            .any(|o| o == "diff_suppression_guard"),
        "required_oracles must only name real tools: {:?}",
        r1_diff.required_oracles
    );
    let r1_scope = r1_diff.risk_tier.critic_blocking_scope();
    assert_eq!(
        r1_scope
            .get("enforce_zero_silent_p2")
            .and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(
        r1_scope
            .get("enforce_full_sanitizer_matrix")
            .and_then(|v| v.as_bool()),
        Some(false)
    );
    assert_eq!(
        r1_scope
            .get("max_remediation_cycles")
            .and_then(|v| v.as_i64()),
        Some(2)
    );

    // R2 rules: CI/hook/harness self-edit, gitleaks, auth/crypto, migrations, lockfiles, ffi/unsafe,
    // removed public API, risk_score >= 0.70.
    for crit in [
        ".agent/policy.md",
        ".mem-harness/config.json",
        ".githooks/pre-commit",
        ".github/workflows/ci.yml",
        ".gitleaks.toml",
        ".gitleaksignore",
        "src/auth/jwt.rs",
        "src/crypto_box.rs",
        "migrations/001_init.sql",
        "Cargo.lock",
        "src/ffi/bridge.rs",
    ] {
        let (tier, reasons) = assess_file(&input(crit, 0.0, false, 0, &none));
        assert_eq!(tier, RiskTier::R2, "{crit} should be R2: {reasons:?}");
        assert!(!reasons.is_empty(), "{crit} missing elevation_reasons");
    }

    let unsafe_lines = vec!["unsafe { std::ptr::null::<u8>().read() }".to_string()];
    assert_eq!(
        assess_file(&input("src/leaf.rs", 0.0, false, 0, &unsafe_lines)).0,
        RiskTier::R2
    );
    assert_eq!(
        assess_file(&input("src/leaf.rs", 0.70, false, 0, &none)).0,
        RiskTier::R2
    );
    assert_eq!(
        assess_file(&input("src/leaf.rs", 0.0, false, 1, &none)).0,
        RiskTier::R2
    );
    let r2_scope = RiskTier::R2.critic_blocking_scope();
    assert_eq!(
        r2_scope
            .get("enforce_full_sanitizer_matrix")
            .and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(
        r2_scope
            .get("enforce_adversarial_gate_redteam")
            .and_then(|v| v.as_bool()),
        Some(true)
    );
    let r3_scope = RiskTier::R3.critic_blocking_scope();
    assert_eq!(RiskTier::parse("R3"), Some(RiskTier::R3));
    assert_eq!(RiskTier::R3.as_str(), "R3");
    assert_eq!(
        r3_scope
            .get("enforce_full_sanitizer_matrix")
            .and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(
        r3_scope
            .get("enforce_adversarial_gate_redteam")
            .and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(
        r3_scope
            .get("enforce_zero_silent_p2")
            .and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(
        r3_scope
            .get("max_remediation_cycles")
            .and_then(|v| v.as_i64()),
        Some(2)
    );
}

#[test]
fn diff_impact_and_risk_map_emit_contract5_gitleaks_r2_and_suppressions() {
    let dir = scratch("contract5");
    write_files(
        &dir,
        &[
            (".gitignore", ".chisel/\n"),
            (
                "Cargo.toml",
                "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            ),
            ("src/lib.rs", "pub mod api;\npub mod consumer;\n"),
            (
                "src/api.rs",
                "pub fn greet(x: i32) -> i32 {\n    x + 1\n}\n\nfn private_leaf() -> i32 {\n    7\n}\n",
            ),
            (
                "src/consumer.rs",
                "use crate::api::greet;\n\npub fn run(x: i32) -> i32 {\n    greet(x)\n}\n",
            ),
            (
                "tests/t.rs",
                "use demo::consumer::run;\n\n#[test]\nfn runs() {\n    assert_eq!(run(1), 2);\n}\n",
            ),
        ],
    );
    init_git(&dir);
    assert_eq!(chisel_run(&dir, &["analyze", "--json"], "").0, 0);

    // 1. risk-map emits top-level & per-file risk_tier + verification_contract.
    let (code, out, err) = chisel_run(&dir, &["risk-map", "--json"], "");
    assert_eq!(code, 0, "{err}");
    let rm = json::parse(&out).unwrap();
    assert!(matches!(s(&rm, "risk_tier"), "R0" | "R1" | "R2"), "{out}");
    assert!(rm.get("verification_contract").is_some(), "{out}");

    // 2. Editing ONLY `.gitleaks.toml` auto-elevates diff_impact to R2; default answer omits
    // verbose fields (`verification_contract`, `tool_ledger`), `--verbose` brings them back.
    fs::write(dir.join(".gitleaks.toml"), "[allowlist]\n").unwrap();
    let (code, out, err) = chisel_run(&dir, &["diff-impact", "--json"], "");
    assert_eq!(code, 0, "{err}");
    let doc = json::parse(&out).unwrap();
    assert_eq!(s(&doc, "risk_tier"), "R2", "{out}");
    assert!(doc.get("verification_contract").is_none(), "{out}");
    assert!(doc.get("tool_ledger").is_none(), "{out}");
    assert!(out.contains("secret-scanner config modified"), "{out}");
    assert!(!out.contains("#107"), "no private issue ids: {out}");

    let (code_v, out_v, err_v) = chisel_run(&dir, &["diff-impact", "--json", "--verbose"], "");
    assert_eq!(code_v, 0, "{err_v}");
    let doc_v = json::parse(&out_v).unwrap();
    let vc = doc_v.get("verification_contract").unwrap();
    assert!(
        vc.get("risk_tier").is_none(),
        "no duplicate risk_tier: {out_v}"
    );
    assert!(
        vc.get("elevation_reasons").is_none(),
        "no duplicate elevation_reasons: {out_v}"
    );
    assert!(
        doc_v
            .get("tool_ledger")
            .and_then(|v| v.as_array())
            .is_some(),
        "{out_v}"
    );
    fs::remove_file(dir.join(".gitleaks.toml")).unwrap();

    // 3. Removing a public API with external callers elevates to R2 + suppression guard flags bare #[allow(.
    fs::write(
        dir.join("src/api.rs"),
        "#[allow(dead_code)]\nfn private_leaf() -> i32 {\n    8\n}\n",
    )
    .unwrap();
    let (code, out, err) = chisel_run(&dir, &["diff-impact", "--json", "--verbose"], "");
    assert_eq!(code, 0, "{err}");
    let doc = json::parse(&out).unwrap();
    assert_eq!(s(&doc, "risk_tier"), "R2", "{out}");
    assert!(out.contains("public API removed"), "{out}");
    let sups = doc.get("suppressions").and_then(|v| v.as_array()).unwrap();
    assert_eq!(sups.len(), 1, "{out}");
    assert_eq!(s(&sups[0], "kind"), "lint_allow", "{out}");
    assert_eq!(s(&sups[0], "file"), "src/api.rs", "{out}");
    assert_eq!(s(&sups[0], "text"), "#[allow(dead_code)]", "{out}");
    assert!(
        sups[0].get("pattern").is_none() && sups[0].get("snippet").is_none(),
        "{out}"
    );
    let ledger = doc.get("tool_ledger").and_then(|v| v.as_array()).unwrap();
    let di = ledger
        .iter()
        .find(|e| s(e, "tool") == "chisel_diff_impact")
        .unwrap();
    assert_eq!(s(di, "status"), "FAIL", "{out}");
}

#[test]
fn monotonic_warning_ceiling_burn_down_ratchet() {
    let dir = scratch("warnings");
    write_files(
        &dir,
        &[(".gitignore", ".chisel/\n"), ("src/a.rs", "fn f() {}\n")],
    );
    init_git(&dir);
    assert_eq!(chisel_run(&dir, &["analyze", "--json"], "").0, 0);

    let (c1, out1, _) = chisel_run(
        &dir,
        &[
            "warning-ceiling",
            "--scope",
            "clippy",
            "--count",
            "5",
            "--json",
        ],
        "",
    );
    assert_eq!(c1, 0, "{out1}");
    let d1 = json::parse(&out1).unwrap();
    assert_eq!(s(&d1, "status"), "initialized");
    assert_eq!(d1.get("ceiling").and_then(|v| v.as_i64()), Some(5));

    let (c2, out2, _) = chisel_run(
        &dir,
        &[
            "warning-ceiling",
            "--scope",
            "clippy",
            "--count",
            "3",
            "--json",
        ],
        "",
    );
    assert_eq!(c2, 0, "{out2}");
    let d2 = json::parse(&out2).unwrap();
    assert_eq!(s(&d2, "status"), "ratcheted");
    assert_eq!(d2.get("ceiling").and_then(|v| v.as_i64()), Some(3));

    let (c3, out3, _) = chisel_run(
        &dir,
        &[
            "warning-ceiling",
            "--scope",
            "clippy",
            "--count",
            "4",
            "--json",
        ],
        "",
    );
    assert_eq!(c3, 1, "{out3}");
    let d3 = json::parse(&out3).unwrap();
    assert_eq!(s(&d3, "status"), "regressed");
    assert_eq!(d3.get("ceiling").and_then(|v| v.as_i64()), Some(3));

    let sample =
        "warning: unused variable `x`\nwarning[E01]: dead code\nwarning: `demo` (lib) generated 2 warnings\n";
    assert_eq!(count_compiler_warnings(sample), 2);
    assert!(evaluate_warning_ceiling("lint", Some(2), 2).passed);
}

#[test]
fn diff_suppression_guard_catches_all_required_patterns() {
    let mut sections = BTreeMap::new();
    sections.insert(
        "src/a.rs".to_string(),
        "@@ -1,0 +1,2 @@\n+#[allow(unused)]\n+#[ignore]\n".to_string(),
    );
    sections.insert(
        "tests/a.py".to_string(),
        "@@ -1,0 +1,3 @@\n+x = 1  # noqa: E501\n+y = 2  # type: ignore\n+@pytest.mark.skip\n"
            .to_string(),
    );
    sections.insert(
        "src/a.ts".to_string(),
        "@@ -1,0 +1,4 @@\n+// @ts-ignore\n+// @ts-expect-error\n+// eslint-disable-next-line\n+it.skip('x', () => {})\n"
            .to_string(),
    );
    sections.insert(
        "a_test.go".to_string(),
        "@@ -1,0 +1,2 @@\n+x := 1 //nolint:errcheck\n+t.Skip(\"later\")\n".to_string(),
    );
    sections.insert(
        "src/a.cpp".to_string(),
        "@@ -1,0 +1,1 @@\n+// NOLINT\n".to_string(),
    );
    sections.insert(
        "scripts/push.sh".to_string(),
        "@@ -1,0 +1,1 @@\n+git commit --no-verify\n".to_string(),
    );
    sections.insert(
        "config.env".to_string(),
        "@@ -1,0 +1,1 @@\n+KEY = \"abc\" # gitleaks:allow\n".to_string(),
    );
    let scan = scan_diff(&sections, &[], &|_| None);
    let kinds: Vec<Kind> = scan.suppressions.iter().map(|h| h.kind).collect();
    assert_eq!(scan.suppressions.len(), 14, "{:?}", scan.suppressions);
    assert!(kinds.contains(&Kind::TestSkip));
    assert!(kinds.contains(&Kind::LintAllow));
    assert!(kinds.contains(&Kind::LintComment));
    assert!(kinds.contains(&Kind::HookBypass));
    assert!(kinds.contains(&Kind::SecretScanAllow));
}

#[test]
fn diff_suppression_guard_handles_whitespace_case_and_multiple_hits_per_line() {
    let diff = "\
@@ -1,0 +1,12 @@
+#[ allow(dead_code) ]
+# [ allow ( unused_variables ) ]
+#![ allow(warnings) ]
+#[ ignore ]
+#[ ignore = \"slow\" ]
+#[ ignore ( \"later\" ) ]
+#[ allow(dead_code) ] #[ ignore ] // GITLEAKS:ALLOW
+// café #[ ignore ]
+#[allowed_custom] #[ignored_attr]
+fn clean_function() -> i32 { 42 }
+#[allow(dead_code, reason = \"explicitly kept\")]
+fn reasoned() {}
";
    let mut sections = BTreeMap::new();
    sections.insert("src/edge.rs".to_string(), diff.to_string());
    let scan = scan_diff(&sections, &[], &|_| None);

    let kinds_on = |line: usize| -> Vec<&'static str> {
        scan.suppressions
            .iter()
            .filter(|h| h.line == line)
            .map(|h| h.kind.as_str())
            .collect()
    };
    assert_eq!(kinds_on(1), vec!["lint_allow"]);
    assert_eq!(kinds_on(2), vec!["lint_allow"]);
    assert_eq!(kinds_on(3), vec!["lint_allow"]);
    assert_eq!(kinds_on(4), vec!["test_skip"]);
    assert_eq!(kinds_on(5), vec!["test_skip"]);
    assert_eq!(kinds_on(6), vec!["test_skip"]);
    assert_eq!(
        kinds_on(7),
        vec!["lint_allow", "test_skip", "secret_scan_allow"]
    );
    assert!(
        kinds_on(8).is_empty(),
        "comment must not trigger Rust attr: {:?}",
        kinds_on(8)
    );
    assert!(
        kinds_on(9).is_empty(),
        "false positives on line 9: {:?}",
        kinds_on(9)
    );
    assert!(kinds_on(10).is_empty());
    assert!(
        kinds_on(11).is_empty(),
        "reasoned allow belongs in allows_with_reason"
    );
    assert_eq!(scan.allows_with_reason.len(), 1);
    assert_eq!(scan.allows_with_reason[0].line, 11);

    // End-to-end `chisel diff-impact --json` catches language-appropriate suppressions only.
    let dir = scratch("sup-edge");
    write_files(
        &dir,
        &[
            (".gitignore", ".chisel/\n"),
            ("src/mod.py", "def f():\n    return 1\n"),
        ],
    );
    init_git(&dir);
    assert_eq!(chisel_run(&dir, &["analyze", "--json"], "").0, 0);
    fs::write(
        dir.join("src/mod.py"),
        "\
def f():
    x = 1  # GITLEAKS:ALLOW
    y = 2  # NOQA
    return x + y
",
    )
    .unwrap();
    let (code, out, err) = chisel_run(&dir, &["diff-impact", "--json", "--verbose"], "");
    assert_eq!(code, 0, "{err}");
    let doc = json::parse(&out).unwrap();
    let sups = doc.get("suppressions").and_then(|v| v.as_array()).unwrap();
    let got: Vec<&str> = sups.iter().map(|h| s(h, "kind")).collect();
    assert_eq!(got, vec!["secret_scan_allow", "lint_comment"], "{out}");
    let ledger = doc.get("tool_ledger").and_then(|v| v.as_array()).unwrap();
    let di = ledger
        .iter()
        .find(|e| s(e, "tool") == "chisel_diff_impact")
        .unwrap();
    assert_eq!(s(di, "status"), "FAIL", "{out}");
}

#[test]
fn readme_catalog_doc_parity_and_zero_deps_lockfile() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let readme = fs::read_to_string(root.join("README.md")).unwrap();
    assert!(
        readme.contains(&format!("**{} MCP tools**", TOOL_NAMES.len())),
        "README must document exact total MCP tool count ({})",
        TOOL_NAMES.len()
    );
    assert!(
        readme.contains(&format!("**{} groups**", GROUPS.len())),
        "README must document exact group count ({})",
        GROUPS.len()
    );
    assert!(
        readme.contains(&format!("**{} read-only**", READ_ONLY.len())),
        "README must document exact read-only count ({})",
        READ_ONLY.len()
    );
    for (group, _) in GROUPS {
        assert!(
            readme.contains(&format!("`{group}`")),
            "README missing group `{group}`"
        );
    }
    for tool in TOOL_NAMES {
        assert!(
            readme.contains(&format!("`{tool}`")),
            "README missing MCP tool `{tool}`"
        );
    }
    // Mem-Harness default-harness.json disabled targets MUST stay valid (ignored_disable == 0).
    let mh_filter = ToolFilter::parse(None, Some("locks,start_job,optimize_storage")).unwrap();
    let exposed = TOOL_NAMES.iter().filter(|t| mh_filter.enabled(t)).count();
    assert!(
        readme.contains(&format!("**{exposed} exposed**")),
        "README must document Mem-Harness exposed count ({exposed})"
    );
    // Zero external dependencies: Cargo.lock has strictly 1 [[package]] entry (chisel 0.28.0).
    let lock = fs::read_to_string(root.join("Cargo.lock")).unwrap();
    assert_eq!(lock.matches("[[package]]").count(), 1, "{lock}");
    assert!(lock.contains("name = \"chisel\""), "{lock}");
    assert!(
        lock.contains(&format!("version = \"{}\"", env!("CARGO_PKG_VERSION"))),
        "{lock}"
    );
}
