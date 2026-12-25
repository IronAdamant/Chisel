//! Law G1 `RunnerGate` & Law G4 shadow-copy build script detector (`chisel runner-gate`).
//!
//! First principles: hiding installed offline fail-closed audit/lint/security gates behind
//! default-off toggles (`WITH_DEEP_AUDIT=0`, `ENABLE_AUDIT=false`, `STRICT=0`, `--strict`,
//! `--full`, `--with-deep-audit`) or CLI waiver flags (`--skip-*`, `--no-strict`,
//! `--inline-suppr`, `--no-verify`, `--no-gpg-sign`) makes default runs appear green while
//! silently skipping policy checks. Equally, build scripts that shadow-copy tracked source
//! trees into `build/`/`dist/` and patch them in place bypass repo scanners (Law G4).
//!
//! Preserves genuinely slow optional lanes (multi-minute fuzzing, cloud E2E, soak tests)
//! while failing closed (`P0 FAIL`) on every offline-audit toggle, waiver backdoor, or
//! unsigned/drifted/unused `.sigillum/allowlist.json` entry.

use crate::allowlist::{self, AllowlistState};
use crate::corpus_guard::collect_git_union_checked;
use crate::git;
use crate::json::Value;
pub use crate::runner_gate_rules::is_canonical_runner;
use crate::runner_gate_rules::{
    collect_staged_files, contains_default_off_toggle, detect_shadow_copy_line, excerpt_of,
    find_cli_waiver,
};
use crate::syntax::{strip_source, StripMode};
use crate::velum::git_union::{DenominatorAccounting, DENOMINATOR_SOURCE};
use crate::velum::root::{strip_verbatim_prefix, validate_root_path};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

/// One `RunnerGate` violation (`P0`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunnerViolation {
    pub rule_id: &'static str,
    pub severity: &'static str,
    pub file: String,
    pub line: usize,
    pub excerpt: String,
    pub remediation: &'static str,
}

impl RunnerViolation {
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

/// Complete report for `chisel runner-gate`.
#[derive(Clone, Debug)]
pub struct RunnerGateReport {
    pub status: &'static str,
    pub scope: &'static str,
    pub scanned_files: usize,
    pub runners_scanned: usize,
    pub skipped_files: usize,
    pub denominator: DenominatorAccounting,
    pub allowlist_status: String,
    pub unused_allowlist_entries: Vec<String>,
    pub exempted_count: usize,
    pub rule_breakdown: BTreeMap<String, usize>,
    pub violations: Vec<RunnerViolation>,
    pub git_commit: Option<String>,
    pub git_tree: Option<String>,
    pub receipt_path: Option<String>,
    pub error: Option<String>,
}

impl RunnerGateReport {
    pub fn passed(&self) -> bool {
        self.status == "pass"
    }

    pub fn to_value(&self) -> Value {
        let denom_json = crate::warm::velum_json_to_value(&self.denominator.to_json())
            .get("denominator")
            .cloned()
            .unwrap_or(Value::Null);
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
        let breakdown_lines: Vec<Value> = self
            .rule_breakdown
            .iter()
            .map(|(k, v)| Value::String(format!("{k}: {v} violation(s)")))
            .collect();
        let mut pairs = vec![
            ("schema_version".into(), Value::Int(1)),
            ("tool".into(), Value::String("chisel".into())),
            ("kind".into(), Value::String("runner_gate".into())),
            ("status".into(), Value::String(self.status.into())),
            ("passed".into(), Value::Bool(self.passed())),
            ("scope".into(), Value::String(self.scope.into())),
            (
                "scanned_files".into(),
                Value::Int(self.scanned_files as i64),
            ),
            (
                "runners_scanned".into(),
                Value::Int(self.runners_scanned as i64),
            ),
            (
                "skipped_files".into(),
                Value::Int(self.skipped_files as i64),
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
                "verbatim_rule_breakdown".into(),
                Value::Array(breakdown_lines),
            ),
            (
                "violations".into(),
                Value::Array(
                    self.violations
                        .iter()
                        .map(RunnerViolation::to_value)
                        .collect(),
                ),
            ),
        ];
        if let Some(c) = &self.git_commit {
            pairs.push(("git_commit".into(), Value::String(c.clone())));
        }
        if let Some(t) = &self.git_tree {
            pairs.push(("git_tree".into(), Value::String(t.clone())));
        }
        if let Some(rp) = &self.receipt_path {
            pairs.push(("receipt_path".into(), Value::String(rp.clone())));
        }
        if let Some(err) = &self.error {
            pairs.push(("error".into(), Value::String(err.clone())));
        }
        Value::object(pairs)
    }
}

/// Execute `RunnerGate` over `--corpus` (default) or `--staged`.
pub fn run_runner_gate(
    repo_root: &Path,
    storage_dir: Option<&Path>,
    staged: bool,
    allow_home_root: bool,
    write_receipt: Option<&Path>,
) -> RunnerGateReport {
    run_runner_gate_with_signers(
        repo_root,
        storage_dir,
        staged,
        allow_home_root,
        write_receipt,
        None,
    )
}

/// Library-only `RunnerGate` entrypoint accepting a test `signers_override` (CLI/MCP always pass `None`).
pub fn run_runner_gate_with_signers(
    repo_root: &Path,
    storage_dir: Option<&Path>,
    staged: bool,
    allow_home_root: bool,
    write_receipt: Option<&Path>,
    signers_override: Option<&Path>,
) -> RunnerGateReport {
    let scope = if staged { "staged" } else { "corpus" };
    let validated = match validate_root_path(repo_root, allow_home_root) {
        Ok(p) => fs::canonicalize(&p)
            .map(|c| strip_verbatim_prefix(&c))
            .unwrap_or(p),
        Err(err) => {
            return fail_runner_report(scope, -1, err.to_string(), "law-g4.invalid-root");
        }
    };

    let (all_files, mut accounting) = if staged {
        match collect_staged_files(&validated) {
            Ok((files, skipped)) => {
                let acc = DenominatorAccounting {
                    source: "git-diff-cached",
                    scanned_file_count: files.len(),
                    skipped_file_count: skipped,
                    skipped_rule_count: 0,
                    subprocess_exit_code: 0,
                    headers_included: true,
                    tests_and_gates_included: true,
                };
                (files, acc)
            }
            Err((code, msg)) => return fail_runner_report(scope, code, msg, "law-g4.git-error"),
        }
    } else {
        match collect_git_union_checked(&validated, allow_home_root) {
            Ok(union) => (union.files, union.accounting),
            Err(err) => {
                return fail_runner_report(
                    scope,
                    err.exit_code(),
                    err.to_string(),
                    "law-g4.denominator-error",
                );
            }
        }
    };

    let mut violations = Vec::new();
    let mut rule_breakdown: BTreeMap<String, usize> = BTreeMap::new();
    let mut matched_allowlist: BTreeSet<String> = BTreeSet::new();
    let mut exempted_count = 0usize;

    let (allowlist_state, allowlist_status) = match allowlist::load_and_verify_with(
        &validated,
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
            violations.push(RunnerViolation {
                rule_id: "law-g2.allowlist-invalid",
                severity: "P0",
                file: allowlist::ALLOWLIST_REL.into(),
                line: 1,
                excerpt: err.message,
                remediation: "Sign .sigillum/allowlist.json with a trusted key under -n sigillum-allowlist or set entries: [].",
            });
            (None, err.code.to_string())
        }
    };

    let mut runners_scanned = 0usize;
    let mut runners_skipped = accounting.skipped_file_count;

    for rel in &all_files {
        if !is_canonical_runner(rel) {
            continue;
        }
        let full = validated.join(rel);
        let text = match fs::read_to_string(&full) {
            Ok(t) => t,
            Err(_) => {
                runners_skipped += 1;
                continue;
            }
        };
        runners_scanned += 1;
        let stripped = strip_source(rel, &text, StripMode::CodeAndStrings);
        let kept_lines: Vec<&str> = stripped.kept.lines().collect();
        let raw_lines: Vec<&str> = text.lines().collect();

        for (idx, kept_line) in kept_lines.iter().enumerate() {
            let line_no = idx + 1;
            let raw_line = raw_lines.get(idx).copied().unwrap_or(kept_line);

            if raw_line.contains("ast-grep-ignore") {
                push_runner_violation(
                    "law-g1.pre-ast-inline-ignore",
                    rel,
                    line_no,
                    raw_line,
                    "Remove ast-grep-ignore from canonical runner script.",
                    &allowlist_state,
                    &mut matched_allowlist,
                    &mut exempted_count,
                    &mut rule_breakdown,
                    &mut violations,
                );
            }

            let win_start = idx.saturating_sub(3);
            let win_end = (idx + 6).min(kept_lines.len());
            let window_lower = kept_lines[win_start..win_end]
                .join("\n")
                .to_ascii_lowercase();
            if contains_default_off_toggle(kept_line, &window_lower) {
                push_runner_violation(
                    "law-g1.default-off-opt-in-gate",
                    rel,
                    line_no,
                    raw_line,
                    "Run installed offline audit gates by default (default = ON); emit [WARN] NOT_INSTALLED / SKIPPED only when live probe confirms binary absent.",
                    &allowlist_state,
                    &mut matched_allowlist,
                    &mut exempted_count,
                    &mut rule_breakdown,
                    &mut violations,
                );
            }

            if find_cli_waiver(kept_line).is_some() {
                push_runner_violation(
                    "law-g1.cli-waiver-backdoor",
                    rel,
                    line_no,
                    raw_line,
                    "Remove CLI waiver flag (--skip-*, --no-strict, --inline-suppr, --no-verify, --no-gpg-sign) from canonical runner.",
                    &allowlist_state,
                    &mut matched_allowlist,
                    &mut exempted_count,
                    &mut rule_breakdown,
                    &mut violations,
                );
            }
        }

        if let Some(copy_line) = detect_shadow_copy_line(&kept_lines) {
            let raw_line = raw_lines.get(copy_line - 1).copied().unwrap_or("");
            push_runner_violation(
                "law-g4.shadow-copy-patch",
                rel,
                copy_line,
                raw_line,
                "Do not copy tracked source trees into build/dist and patch them in place; edit tracked sources directly so gates scan the real code.",
                &allowlist_state,
                &mut matched_allowlist,
                &mut exempted_count,
                &mut rule_breakdown,
                &mut violations,
            );
        }
    }

    accounting.skipped_file_count = runners_skipped;

    let mut unused_allowlist_entries = Vec::new();
    if !staged {
        if let Some(AllowlistState::Verified { entries, .. }) = &allowlist_state {
            for entry in entries {
                let applies_here = match entry.rule_id.as_str() {
                    "law-g1.default-off-opt-in-gate"
                    | "law-g1.cli-waiver-backdoor"
                    | "law-g4.shadow-copy-patch" => true,
                    "law-g1.pre-ast-inline-ignore" | "*" => is_canonical_runner(&entry.path),
                    _ => false,
                };
                if applies_here && !matched_allowlist.contains(&entry.id) {
                    unused_allowlist_entries.push(entry.id.clone());
                    *rule_breakdown
                        .entry("law-g2.unused-allowlist-entry".into())
                        .or_insert(0) += 1;
                    violations.push(RunnerViolation {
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
    }

    let denom_error = accounting
        .fail_closed_reason()
        .map(|r| format!("Law G4 fail-closed: {r}"));
    let passed =
        violations.is_empty() && unused_allowlist_entries.is_empty() && denom_error.is_none();

    let git_commit = git::head_commit_fast(&validated);
    let git_tree = git::worktree_tree(&validated, &[".chisel".to_string()]).map(|wt| wt.tree);

    let mut report = RunnerGateReport {
        status: if passed { "pass" } else { "fail" },
        scope,
        scanned_files: accounting.scanned_file_count,
        runners_scanned,
        skipped_files: runners_skipped,
        denominator: accounting,
        allowlist_status,
        unused_allowlist_entries,
        exempted_count,
        rule_breakdown,
        violations,
        git_commit,
        git_tree,
        receipt_path: None,
        error: denom_error,
    };

    if let Some(dest) = write_receipt {
        let raw_dest = dest.to_string_lossy();
        match crate::allowlist_sig::resolve_contained_receipt_write(
            &validated,
            storage_dir,
            &raw_dest,
        ) {
            Ok(abs) => {
                if let Some(parent) = abs.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let display = abs
                    .strip_prefix(&validated)
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|_| abs.to_string_lossy().replace('\\', "/"));
                report.receipt_path = Some(display);
                if let Ok(text) = crate::json::to_string_pretty(&report.to_value()) {
                    let _ = fs::write(&abs, text);
                }
            }
            Err(msg) => {
                report.status = "fail";
                report.error = Some(msg);
            }
        }
    }

    report
}

#[allow(
    clippy::too_many_arguments,
    reason = "internal violation recording helper"
)]
fn push_runner_violation(
    rule_id: &'static str,
    file: &str,
    line: usize,
    raw_line: &str,
    remediation: &'static str,
    allowlist_state: &Option<AllowlistState>,
    matched_allowlist: &mut BTreeSet<String>,
    exempted_count: &mut usize,
    rule_breakdown: &mut BTreeMap<String, usize>,
    violations: &mut Vec<RunnerViolation>,
) {
    if allowlist_state
        .as_ref()
        .is_some_and(|al| al.match_entry(rule_id, file, line, matched_allowlist))
    {
        *exempted_count += 1;
        return;
    }
    *rule_breakdown.entry(rule_id.into()).or_insert(0) += 1;
    violations.push(RunnerViolation {
        rule_id,
        severity: "P0",
        file: file.to_string(),
        line,
        excerpt: excerpt_of(raw_line),
        remediation,
    });
}

fn fail_runner_report(
    scope: &'static str,
    exit_code: i32,
    message: String,
    rule_key: &str,
) -> RunnerGateReport {
    let mut breakdown = BTreeMap::new();
    breakdown.insert(rule_key.into(), 1);
    RunnerGateReport {
        status: "fail",
        scope,
        scanned_files: 0,
        runners_scanned: 0,
        skipped_files: 0,
        denominator: DenominatorAccounting {
            source: DENOMINATOR_SOURCE,
            scanned_file_count: 0,
            skipped_file_count: 0,
            skipped_rule_count: 0,
            subprocess_exit_code: exit_code,
            headers_included: true,
            tests_and_gates_included: true,
        },
        allowlist_status: "not_checked".into(),
        unused_allowlist_entries: Vec::new(),
        exempted_count: 0,
        rule_breakdown: breakdown,
        violations: Vec::new(),
        git_commit: None,
        git_tree: None,
        receipt_path: None,
        error: Some(message),
    }
}
