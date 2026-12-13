//! Deterministic R0/R1/R2 blast-radius risk-tier policy and verification contracts (Contract 5).
//!
//! First principles: quantitative churn/coupling scores alone cannot catch a one-line edit to an
//! auth verifier, a secret-scanner ignore file, or a `.agent/` gate rule. Combining the 6-signal
//! risk score with deterministic path, AST-symbol, SCC-cycle, and diff-content rules makes risk
//! classification reproducible and policy-enforced for downstream verification contracts.

use crate::json::Value;

/// Deterministic blast-radius risk tier ordered R0 < R1 < R2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RiskTier {
    R0,
    R1,
    R2,
}

impl RiskTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::R0 => "R0",
            Self::R1 => "R1",
            Self::R2 => "R2",
        }
    }

    pub fn critic_blocking_scope(self) -> Value {
        let (sanitizers, redteam, zero_p2, cycles) = match self {
            Self::R0 => (false, false, false, 0),
            Self::R1 => (false, false, true, 2),
            Self::R2 => (true, true, true, 2),
        };
        Value::object(vec![
            (
                "enforce_full_sanitizer_matrix".into(),
                Value::Bool(sanitizers),
            ),
            (
                "enforce_adversarial_gate_redteam".into(),
                Value::Bool(redteam),
            ),
            ("enforce_zero_silent_p2".into(), Value::Bool(zero_p2)),
            ("max_remediation_cycles".into(), Value::Int(cycles)),
        ])
    }
}

/// Signals for deterministic per-file risk-tier evaluation.
pub struct FileRiskInput<'a> {
    pub path: &'a str,
    pub risk_score: f64,
    pub in_import_cycle: bool,
    pub removed_public_with_callers: usize,
    pub modified_public_with_callers: usize,
    pub added_lines: &'a [String],
}

/// Combined Contract 5 risk assessment and verification contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RiskAssessment {
    pub risk_tier: RiskTier,
    pub elevation_reasons: Vec<String>,
    pub required_oracles: Vec<String>,
}

impl RiskAssessment {
    pub fn verification_contract_value(&self) -> Value {
        Value::object(vec![
            (
                "risk_tier".into(),
                Value::String(self.risk_tier.as_str().into()),
            ),
            (
                "elevation_reasons".into(),
                Value::Array(
                    self.elevation_reasons
                        .iter()
                        .cloned()
                        .map(Value::String)
                        .collect(),
                ),
            ),
            (
                "required_oracles".into(),
                Value::Array(
                    self.required_oracles
                        .iter()
                        .cloned()
                        .map(Value::String)
                        .collect(),
                ),
            ),
            (
                "critic_blocking_scope".into(),
                self.risk_tier.critic_blocking_scope(),
            ),
        ])
    }
}

/// Split a normalized path into lowercase identifier tokens across `/`, `_`, `-`, `.`, and camelCase.
fn path_tokens(path: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let flush = |cur: &mut String, tokens: &mut Vec<String>| {
        if !cur.is_empty() {
            tokens.push(cur.to_ascii_lowercase());
            cur.clear();
        }
    };
    let mut prev_lower = false;
    for ch in path.chars() {
        if !ch.is_ascii_alphanumeric() {
            flush(&mut cur, &mut tokens);
            prev_lower = false;
            continue;
        }
        if ch.is_ascii_uppercase() && prev_lower {
            flush(&mut cur, &mut tokens);
        }
        cur.push(ch);
        prev_lower = ch.is_ascii_lowercase() || ch.is_ascii_digit();
    }
    flush(&mut cur, &mut tokens);
    tokens
}

fn norm_path(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches("./").to_string()
}

pub fn is_harness_self_edit(path: &str) -> bool {
    let p = norm_path(path);
    p.starts_with(".agent/")
        || p == ".agent"
        || p.starts_with(".mem-harness/")
        || p == ".mem-harness"
        || p.starts_with(".githooks/")
        || p.starts_with(".github/workflows/")
        || p.starts_with("ci/")
}

pub fn is_secret_scanner_config(path: &str) -> bool {
    let p = norm_path(path).to_ascii_lowercase();
    let base = p.rsplit('/').next().unwrap_or(p.as_str());
    base == ".gitleaks.toml"
        || base == ".gitleaksignore"
        || base.starts_with(".trufflehog")
        || base.starts_with(".secretlint")
        || p.contains("gitleaks")
}

pub fn is_persistence_migration_or_lockfile(path: &str) -> bool {
    let lower = norm_path(path).to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or(lower.as_str());
    if lower.starts_with("migrations/") || lower.contains("/migrations/") || lower.ends_with(".sql")
    {
        return true;
    }
    matches!(
        base,
        "cargo.lock"
            | "package-lock.json"
            | "pnpm-lock.yaml"
            | "yarn.lock"
            | "go.sum"
            | "poetry.lock"
            | "uv.lock"
    ) || base.ends_with(".lock")
}

pub fn is_non_critical_manifest(path: &str) -> bool {
    let p = norm_path(path);
    let base = p.rsplit('/').next().unwrap_or(p.as_str());
    matches!(
        base,
        "Cargo.toml" | "pyproject.toml" | "package.json" | "tsconfig.json" | "go.mod"
    )
}

pub fn is_doc_path(path: &str) -> bool {
    if is_harness_self_edit(path) || is_secret_scanner_config(path) {
        return false;
    }
    let lower = norm_path(path).to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or(lower.as_str());
    lower.ends_with(".md")
        || lower.starts_with("docs/")
        || lower.contains("/docs/")
        || base.starts_with("readme")
        || base.starts_with("changelog")
        || base.starts_with("license")
        || lower.ends_with(".txt")
        || lower.ends_with(".rst")
}

fn auth_crypto_token(path: &str) -> Option<&'static str> {
    const AUTH_TOKENS: [&str; 22] = [
        "auth",
        "authn",
        "authz",
        "crypto",
        "cryptography",
        "cipher",
        "oauth",
        "oauth2",
        "jwt",
        "tls",
        "ssl",
        "cert",
        "certs",
        "secret",
        "secrets",
        "token",
        "tokens",
        "sigillum",
        "sign",
        "rbac",
        "acl",
        "permission",
    ];
    let p = norm_path(path).to_ascii_lowercase();
    if p.contains("verify_sig") || p.contains("verify-sig") {
        return Some("verify_sig");
    }
    for tok in path_tokens(&p) {
        if tok == "permissions" {
            return Some("permission");
        }
        if let Some(hit) = AUTH_TOKENS.iter().find(|&&k| k == tok.as_str()) {
            return Some(hit);
        }
    }
    None
}

fn ffi_concurrency_token(path: &str) -> Option<&'static str> {
    const TOKENS: [&str; 9] = [
        "ffi", "unsafe", "lock", "locks", "mutex", "atomic", "sandbox", "wire", "proto",
    ];
    for tok in path_tokens(&norm_path(path)) {
        if let Some(hit) = TOKENS.iter().find(|&&k| k == tok.as_str()) {
            return Some(hit);
        }
    }
    None
}

fn added_unsafe_ffi_marker(lines: &[String]) -> Option<&'static str> {
    for line in lines {
        let trimmed = line.trim();
        if trimmed.starts_with("//")
            || (trimmed.starts_with('#') && !trimmed.starts_with("#["))
            || trimmed.starts_with("/*")
            || trimmed.starts_with('*')
        {
            continue;
        }
        for (needle, label) in [
            ("unsafe {", "unsafe {"),
            ("unsafe{", "unsafe {"),
            ("unsafe fn ", "unsafe fn"),
            ("extern \"C\"", "extern \"C\""),
            ("#[no_mangle]", "#[no_mangle]"),
        ] {
            if trimmed.contains(needle) {
                return Some(label);
            }
        }
    }
    None
}

fn push_unique(vec: &mut Vec<String>, reason: String) {
    if !vec.contains(&reason) {
        vec.push(reason);
    }
}

/// Evaluate Contract 5 rules for a single file. Highest tier wins (R2 > R1 > R0).
pub fn assess_file(input: &FileRiskInput<'_>) -> (RiskTier, Vec<String>) {
    let mut tier = RiskTier::R0;
    let mut reasons = Vec::new();
    let path = norm_path(input.path);
    let mut r2 = |msg: String| {
        tier = RiskTier::R2;
        push_unique(&mut reasons, msg);
    };

    if is_harness_self_edit(&path) {
        r2(format!("harness/gate self-edit: {path}"));
    }
    if is_secret_scanner_config(&path) {
        r2(format!("secret-scanner config modified: {path} (#107)"));
    }
    if let Some(tok) = auth_crypto_token(&path) {
        r2(format!(
            "critical path match: {path} (auth/crypto boundary: {tok})"
        ));
    }
    if is_persistence_migration_or_lockfile(&path) {
        r2(format!("persistence/migration/lockfile boundary: {path}"));
    }
    if let Some(tok) = ffi_concurrency_token(&path) {
        r2(format!("ffi/unsafe/concurrency path match: {path} ({tok})"));
    }
    if let Some(marker) = added_unsafe_ffi_marker(input.added_lines) {
        r2(format!("diff introduces {marker} in {path}"));
    }
    if input.removed_public_with_callers > 0 {
        r2(format!(
            "public API removed with {} afferent caller(s): {path}",
            input.removed_public_with_callers
        ));
    }
    if input.risk_score >= 0.70 {
        r2(format!(
            "high quantitative risk_score ({:.2} >= 0.70): {path}",
            input.risk_score
        ));
    }
    if input.in_import_cycle {
        r2(format!(
            "file participates in Tarjan SCC import cycle: {path}"
        ));
    }

    if tier < RiskTier::R2 {
        let mut r1 = |msg: String| {
            tier = tier.max(RiskTier::R1);
            push_unique(&mut reasons, msg);
        };
        if input.modified_public_with_callers > 0 {
            r1(format!(
                "public symbol modified with {} afferent caller(s): {path}",
                input.modified_public_with_callers
            ));
        }
        if is_non_critical_manifest(&path) {
            r1(format!("project manifest/config changed: {path}"));
        }
        if input.risk_score >= 0.35 {
            r1(format!(
                "elevated quantitative risk_score ({:.2} >= 0.35): {path}",
                input.risk_score
            ));
        }
    }

    (tier, reasons)
}

fn finalize_oracles(
    tier: RiskTier,
    files: &[FileRiskInput<'_>],
    non_doc_code_files: usize,
    run_commands: &[String],
) -> Vec<String> {
    let mut oracles = Vec::new();
    for cmd in run_commands.iter().take(4) {
        push_unique(&mut oracles, cmd.clone());
    }
    if oracles.is_empty() && non_doc_code_files > 0 {
        push_unique(&mut oracles, infer_default_oracle(files).into());
    }
    if !files.is_empty() && (tier >= RiskTier::R1 || non_doc_code_files > 0) {
        push_unique(&mut oracles, "diff_suppression_guard".into());
    }
    if tier == RiskTier::R2 {
        push_unique(&mut oracles, "probatio_mutate_diff".into());
    }
    oracles
}

/// Evaluate Contract 5 rules across a diff and synthesize `verification_contract`.
pub fn assess_diff(
    files: &[FileRiskInput<'_>],
    impacted_test_files: usize,
    run_commands: &[String],
) -> RiskAssessment {
    let mut tier = RiskTier::R0;
    let mut reasons = Vec::new();
    let mut non_doc_code_files = 0usize;
    for f in files {
        let (ft, fr) = assess_file(f);
        tier = tier.max(ft);
        for r in fr {
            push_unique(&mut reasons, r);
        }
        if !is_doc_path(f.path) && crate::extract::path_has_code_extension(f.path) {
            non_doc_code_files += 1;
        }
    }
    if non_doc_code_files > 1 {
        tier = tier.max(RiskTier::R1);
        push_unique(
            &mut reasons,
            format!("multiple non-doc code files changed ({non_doc_code_files} > 1)"),
        );
    }
    if impacted_test_files > 1 {
        tier = tier.max(RiskTier::R1);
        push_unique(
            &mut reasons,
            format!("impacted tests span {impacted_test_files} test files (> 1)"),
        );
    }
    let required_oracles = finalize_oracles(tier, files, non_doc_code_files, run_commands);
    RiskAssessment {
        risk_tier: tier,
        elevation_reasons: reasons,
        required_oracles,
    }
}

/// Aggregate per-file Contract 5 tiers across a whole `risk_map` snapshot.
pub fn assess_risk_map(files: &[FileRiskInput<'_>]) -> RiskAssessment {
    let mut tier = RiskTier::R0;
    let mut reasons = Vec::new();
    for f in files {
        let (ft, fr) = assess_file(f);
        tier = tier.max(ft);
        for r in fr {
            push_unique(&mut reasons, r);
        }
    }
    let required_oracles = finalize_oracles(tier, files, files.len(), &[]);
    RiskAssessment {
        risk_tier: tier,
        elevation_reasons: reasons,
        required_oracles,
    }
}

fn infer_default_oracle(files: &[FileRiskInput<'_>]) -> &'static str {
    for f in files {
        if f.path.ends_with(".rs") {
            return "cargo test";
        }
        if f.path.ends_with(".py") {
            return "pytest";
        }
        if f.path.ends_with(".go") {
            return "go test ./...";
        }
        if matches!(
            f.path.rsplit('.').next(),
            Some("ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs")
        ) {
            return "npm test";
        }
    }
    "targeted_tests"
}
