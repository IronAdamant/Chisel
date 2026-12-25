//! Whole-corpus raw UTF-8 pre-AST suppression scanner (Law G1 + Law G2 + Law G4).
//!
//! First principles: inline suppression markers (`ast-grep-ignore`, blanket `# noqa`,
//! `NOLINT`, `eslint-disable`, etc.) blind AST matchers and linters BEFORE they evaluate
//! code. This module therefore scans raw UTF-8 bytes over the full Law G4 working-tree
//! denominator (`velum::git_union`: tracked + untracked minus deleted, preserving C/C++
//! headers and never exempting `tests/**` or `gates/**`), carving out strictly declarative
//! `sgconfig.yml` `testConfigs` YAML fixtures, and enforcing hardcoded `.sigillum/allowlist.json`
//! verification + zero unused/stale entries.

pub use super::corpus_rules::is_sgconfig_test_yaml;
use super::corpus_rules::{
    is_pass1_lint_marker, lint_comment_has_rule_and_why, parse_sgconfig_test_configs,
    pre_ast_line_check, PreAstOutcome,
};
use super::lang::line_hits;
use super::lex::{classify, Family, Lexed, Syntax};
use super::{Finding, Kind};
use crate::allowlist::{self, AllowlistState};
use crate::corpus_guard::collect_git_union_checked;
use crate::json::Value;
use crate::velum::git_union::{DenominatorAccounting, DENOMINATOR_SOURCE};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

/// One Law G1 corpus violation with verbatim rule ID and remediation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CorpusViolation {
    pub rule_id: &'static str,
    pub severity: &'static str,
    pub file: String,
    pub line: usize,
    pub excerpt: String,
    pub remediation: &'static str,
}

impl CorpusViolation {
    pub fn to_value(&self) -> Value {
        Value::object(vec![
            ("rule_id".into(), Value::String(self.rule_id.into())),
            ("severity".into(), Value::String(self.severity.into())),
            ("file".into(), Value::String(self.file.clone())),
            ("line".into(), Value::Int(self.line as i64)),
            ("excerpt".into(), Value::String(self.excerpt.clone())),
            ("remediation".into(), Value::String(self.remediation.into())),
        ])
    }
}

/// Result of `chisel suppress-scan --corpus`.
#[derive(Clone, Debug)]
pub struct CorpusScanReport {
    pub status: &'static str,
    pub denominator: DenominatorAccounting,
    pub allowlist_status: String,
    pub unused_allowlist_entries: Vec<String>,
    pub exempted_count: usize,
    pub violations: Vec<CorpusViolation>,
    pub allows_with_reason: Vec<Finding>,
    pub rule_breakdown: BTreeMap<String, usize>,
    pub error: Option<String>,
}

impl CorpusScanReport {
    pub fn passed(&self) -> bool {
        self.status == "pass"
    }

    pub fn to_value(&self) -> Value {
        let breakdown = Value::object(
            self.rule_breakdown
                .iter()
                .map(|(k, v)| {
                    (
                        crate::json::SharedStr::from(k.clone()),
                        Value::Int(*v as i64),
                    )
                })
                .collect(),
        );
        let denom_json = crate::warm::velum_json_to_value(&self.denominator.to_json())
            .get("denominator")
            .cloned()
            .unwrap_or(Value::Null);
        let mut pairs = vec![
            ("schema_version".into(), Value::Int(1)),
            ("status".into(), Value::String(self.status.into())),
            (
                "scanned_files".into(),
                Value::Int(self.denominator.scanned_file_count as i64),
            ),
            (
                "skipped_files".into(),
                Value::Int(self.denominator.skipped_file_count as i64),
            ),
            ("denominator".into(), denom_json),
            (
                "subprocess_exit_code".into(),
                Value::Int(i64::from(self.denominator.subprocess_exit_code)),
            ),
            (
                "allowlist_status".into(),
                Value::String(self.allowlist_status.clone()),
            ),
            (
                "exempted_count".into(),
                Value::Int(self.exempted_count as i64),
            ),
            (
                "unused_allowlist_entries".into(),
                Value::Array(
                    self.unused_allowlist_entries
                        .iter()
                        .cloned()
                        .map(Value::String)
                        .collect(),
                ),
            ),
            ("rule_breakdown".into(), breakdown),
            (
                "violations".into(),
                Value::Array(
                    self.violations
                        .iter()
                        .map(CorpusViolation::to_value)
                        .collect(),
                ),
            ),
            (
                "allows_with_reason".into(),
                Value::Array(
                    self.allows_with_reason
                        .iter()
                        .map(Finding::to_value)
                        .collect(),
                ),
            ),
        ];
        if let Some(err) = &self.error {
            pairs.push(("error".into(), Value::String(err.clone())));
        }
        Value::object(pairs)
    }
}

fn is_corpus_suppression_rule(rule_id: &str) -> bool {
    matches!(
        rule_id,
        "law-g1.pre-ast-inline-ignore"
            | "law-g1.test-skip"
            | "law-g1.rust-bare-allow"
            | "law-g1.secret-scan-allow"
            | "*"
    )
}

fn one_line_excerpt(raw: &str) -> String {
    let flat: String = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(160)
        .collect();
    crate::sanitize::sanitize_untrusted_text(&flat)
}

/// Run the Law G1 whole-corpus pre-AST suppression scan across `repo_root`.
pub fn scan_corpus(repo_root: &Path, allow_home_root: bool) -> CorpusScanReport {
    scan_corpus_with_signers(repo_root, allow_home_root, None)
}

/// Library-only corpus scanner accepting a test `signers_override` (CLI/MCP always pass `None`).
pub fn scan_corpus_with_signers(
    repo_root: &Path,
    allow_home_root: bool,
    signers_override: Option<&Path>,
) -> CorpusScanReport {
    let union = match collect_git_union_checked(repo_root, allow_home_root) {
        Ok(u) => u,
        Err(err) => {
            let mut breakdown = BTreeMap::new();
            breakdown.insert("law-g4.denominator-error".into(), 1);
            return CorpusScanReport {
                status: "fail",
                denominator: DenominatorAccounting {
                    source: DENOMINATOR_SOURCE,
                    scanned_file_count: 0,
                    skipped_file_count: 0,
                    skipped_rule_count: 0,
                    subprocess_exit_code: err.exit_code(),
                    headers_included: true,
                    tests_and_gates_included: true,
                },
                allowlist_status: "not_checked".into(),
                unused_allowlist_entries: Vec::new(),
                exempted_count: 0,
                violations: Vec::new(),
                allows_with_reason: Vec::new(),
                rule_breakdown: breakdown,
                error: Some(err.to_string()),
            };
        }
    };

    let mut accounting = union.accounting;
    let mut violations = Vec::new();
    let mut allows_with_reason = Vec::new();
    let mut rule_breakdown: BTreeMap<String, usize> = BTreeMap::new();
    let mut matched_allowlist: BTreeSet<String> = BTreeSet::new();
    let mut exempted_count = 0usize;

    let (allowlist_state, allowlist_status) = match allowlist::load_and_verify_with(
        &union.repo_root,
        signers_override,
    ) {
        Ok(state) => {
            let label = state.status_label().to_string();
            (Some(state), label)
        }
        Err(err) => {
            *rule_breakdown
                .entry("law-g2.allowlist-invalid".into())
                .or_insert(0) += 1;
            violations.push(CorpusViolation {
                rule_id: "law-g2.allowlist-invalid",
                severity: "P0",
                file: allowlist::ALLOWLIST_REL.into(),
                line: 1,
                excerpt: err.message,
                remediation: "Fix or sign .sigillum/allowlist.json with a trusted key under -n sigillum-allowlist, or set entries: [].",
            });
            (None, err.code.to_string())
        }
    };

    let sg_test_dirs = parse_sgconfig_test_configs(&union.repo_root);
    let mut scanned_regular = 0usize;
    let mut skipped_unreadable = accounting.skipped_file_count;

    for rel in &union.files {
        if rel == allowlist::ALLOWLIST_REL || rel == allowlist::ALLOWLIST_SIG_REL {
            scanned_regular += 1;
            continue;
        }
        if is_sgconfig_test_yaml(rel, &sg_test_dirs) {
            scanned_regular += 1;
            continue;
        }
        let (syntax, family) = classify(rel);
        let full = union.repo_root.join(rel);
        let raw_bytes = match fs::read(&full) {
            Ok(b) => b,
            Err(_) => {
                skipped_unreadable += 1;
                continue;
            }
        };
        scanned_regular += 1;
        // Skip prose docs and genuine binary blobs (unknown non-code extensions containing NUL).
        // Known code/script/config files are NEVER blinded by embedded `\x00` bytes.
        if family == Family::Prose
            || (family == Family::Other && syntax == Syntax::Plain && raw_bytes.contains(&0))
        {
            continue;
        }
        let Ok(text) = std::str::from_utf8(&raw_bytes) else {
            skipped_unreadable += 1;
            continue;
        };

        // Pass 1 (Pre-AST raw UTF-8 scan): runs BEFORE any syntax/AST pass.
        // Tracks only Pass-1 lint-comment handling so a reasoned lint comment on a line
        // can NEVER shadow `#[ignore]`, `gitleaks:allow`, `#[allow]`, or other Pass-2 hits.
        let mut pass1_lint_lines: BTreeSet<usize> = BTreeSet::new();
        for (idx, line) in text.lines().enumerate() {
            let line_no = idx + 1;
            match pre_ast_line_check(line) {
                Some(PreAstOutcome::ReasonedAllow) => {
                    allows_with_reason.push(Finding {
                        file: rel.clone(),
                        line: line_no,
                        kind: Kind::LintComment,
                        text: one_line_excerpt(line),
                    });
                    pass1_lint_lines.insert(line_no);
                }
                Some(PreAstOutcome::Violation(rule_id, remediation)) => {
                    pass1_lint_lines.insert(line_no);
                    if allowlist_state.as_ref().is_some_and(|al| {
                        al.match_entry(rule_id, rel, line_no, &mut matched_allowlist)
                    }) {
                        exempted_count += 1;
                        continue;
                    }
                    *rule_breakdown.entry(rule_id.into()).or_insert(0) += 1;
                    violations.push(CorpusViolation {
                        rule_id,
                        severity: "P0",
                        file: rel.clone(),
                        line: line_no,
                        excerpt: one_line_excerpt(line),
                        remediation,
                    });
                }
                None => {}
            }
        }

        // Pass 2: syntax-aware suppression detectors (Rust #[allow]/#[ignore], Python # noqa,
        // Go //nolint, TS @ts-expect-error, gitleaks:allow, test skips).
        let lx = Lexed::new(text, syntax);
        for line_idx in 0..lx.line_count() {
            let line_no = line_idx + 1;
            for hit in line_hits(&lx, line_idx, syntax, family) {
                if hit.kind == Kind::LintComment
                    && pass1_lint_lines.contains(&line_no)
                    && is_pass1_lint_marker(&hit.mark)
                {
                    continue;
                }
                if hit.kind == Kind::LintAllow && hit.with_reason {
                    allows_with_reason.push(Finding {
                        file: rel.clone(),
                        line: line_no,
                        kind: hit.kind,
                        text: one_line_excerpt(lx.line(line_idx)),
                    });
                    continue;
                }
                if hit.kind == Kind::LintComment && lint_comment_has_rule_and_why(&hit.mark) {
                    allows_with_reason.push(Finding {
                        file: rel.clone(),
                        line: line_no,
                        kind: hit.kind,
                        text: one_line_excerpt(lx.line(line_idx)),
                    });
                    continue;
                }
                let rule_id = match hit.kind {
                    Kind::TestSkip => "law-g1.test-skip",
                    Kind::LintAllow => "law-g1.rust-bare-allow",
                    Kind::LintComment => "law-g1.pre-ast-inline-ignore",
                    Kind::HookBypass => "law-g1.cli-waiver-backdoor",
                    Kind::SecretScanAllow => "law-g1.secret-scan-allow",
                };
                if allowlist_state
                    .as_ref()
                    .is_some_and(|al| al.match_entry(rule_id, rel, line_no, &mut matched_allowlist))
                {
                    exempted_count += 1;
                    continue;
                }
                *rule_breakdown.entry(rule_id.into()).or_insert(0) += 1;
                violations.push(CorpusViolation {
                    rule_id,
                    severity: "P0",
                    file: rel.clone(),
                    line: line_no,
                    excerpt: one_line_excerpt(lx.line(line_idx)),
                    remediation: "Remove unauthorized inline suppression or add a signed .sigillum/allowlist.json entry.",
                });
            }
        }
    }

    accounting.scanned_file_count = scanned_regular;
    accounting.skipped_file_count = skipped_unreadable;

    // Law G2 stale/unused entry fail-closed enforcement.
    let mut unused_allowlist_entries = Vec::new();
    if let Some(AllowlistState::Verified { entries, .. }) = &allowlist_state {
        for entry in entries {
            if is_corpus_suppression_rule(&entry.rule_id) && !matched_allowlist.contains(&entry.id)
            {
                unused_allowlist_entries.push(entry.id.clone());
                *rule_breakdown
                    .entry("law-g2.unused-allowlist-entry".into())
                    .or_insert(0) += 1;
                violations.push(CorpusViolation {
                    rule_id: "law-g2.unused-allowlist-entry",
                    severity: "P0",
                    file: entry.path.clone(),
                    line: entry.line,
                    excerpt: format!(
                        "unused/stale allowlist entry '{}' ({})",
                        entry.id, entry.rule_id
                    ),
                    remediation:
                        "Remove stale allowlist entry and re-sign .sigillum/allowlist.json.",
                });
            }
        }
    }

    let denom_error = accounting
        .fail_closed_reason()
        .map(|r| format!("Law G4 fail-closed: {r}"));
    let passed =
        violations.is_empty() && unused_allowlist_entries.is_empty() && denom_error.is_none();

    CorpusScanReport {
        status: if passed { "pass" } else { "fail" },
        denominator: accounting,
        allowlist_status,
        unused_allowlist_entries,
        exempted_count,
        violations,
        allows_with_reason,
        rule_breakdown,
        error: denom_error,
    }
}
