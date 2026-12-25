//! Law G5 cross-file 3-link conjunctive proof-citation verifier (`chisel verify-citation`).
//!
//! First principles: comments or claims citing a verifying test rot silently when the test
//! is deleted, renamed, marked `#[ignore]`/`skip`, or stops calling the guarded production
//! symbol. This verifier enforces a strict 3-link conjunctive proof with zero substring-only
//! matching and writes a git-tree-stamped receipt for Adsertio's read-only `proof-cite:`
//! evidence adapter:
//! 1. Executable non-skipped test AST node (`test_node_exists && test_not_skipped`).
//! 2. Direct or transitive call edge from the test body to the production symbol
//!    (`invokes_target_symbol`, evaluated on comment-and-string-stripped code).
//! 3. Live machine-readable test receipt or Chisel snapshot recording `executed_count >= 1`
//!    and passing status on the current working tree.

use crate::citation_checks::{check_call_edge, check_live_receipt, test_unit_is_skipped};
use crate::engine::{looks_like_test, Engine};
use crate::extract::{self, CodeUnit};
use crate::git;
use crate::hash::sha256_hex;
use crate::json::{self, Value};
use crate::velum::root::{strip_verbatim_prefix, validate_root_path};
use std::fs;
use std::path::{Path, PathBuf};

/// Parsed proof-citation coordinates (`test_file::test_symbol -> target_file::target_symbol`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CitationSpec {
    pub test_file: String,
    pub test_symbol: String,
    pub target_file: String,
    pub target_symbol: String,
    pub receipt_hint: Option<String>,
}

impl CitationSpec {
    pub fn display_citation(&self) -> String {
        format!(
            "{}::{} -> {}::{}",
            self.test_file, self.test_symbol, self.target_file, self.target_symbol
        )
    }

    /// Parse either `"tests/a.rs::t -> src/a.rs::f"` or
    /// `"proof-cite:tests/a.rs::t->target:src/a.rs::f@receipt.json"`.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw
            .trim()
            .strip_prefix("proof-cite:")
            .or_else(|| raw.trim().strip_prefix("proof-test:"))
            .unwrap_or(raw.trim());
        let (body, receipt_hint) = match trimmed.split_once('@') {
            Some((b, r)) if !r.trim().is_empty() => (b.trim(), Some(r.trim().to_string())),
            _ => (trimmed, None),
        };
        let (lhs, rhs) = body
            .split_once("->")
            .ok_or_else(|| format!("citation must contain '->': '{raw}'"))?;
        let rhs = rhs.trim().strip_prefix("target:").unwrap_or(rhs.trim());
        let (test_file, test_symbol) = split_file_symbol(lhs.trim())?;
        let (target_file, target_symbol) = split_file_symbol(rhs.trim())?;
        Ok(Self {
            test_file,
            test_symbol,
            target_file,
            target_symbol,
            receipt_hint,
        })
    }
}

pub fn split_file_symbol(raw: &str) -> Result<(String, String), String> {
    let (file, sym) = raw
        .split_once("::")
        .ok_or_else(|| format!("expected '<file>::<symbol>', got '{raw}'"))?;
    let file = file.trim().replace('\\', "/");
    let sym = sym.trim().to_string();
    if file.is_empty() || sym.is_empty() {
        return Err(format!("empty file or symbol in '{raw}'"));
    }
    Ok((file, sym))
}

/// Verification result for `chisel verify-citation`.
#[derive(Clone, Debug)]
pub struct CitationReport {
    pub status: &'static str,
    pub citation: String,
    pub test_file: String,
    pub test_symbol: String,
    pub target_file: String,
    pub target_symbol: String,
    pub test_node_exists: bool,
    pub test_not_skipped: bool,
    pub invokes_target_symbol: bool,
    pub live_executed_count: u64,
    pub git_commit: Option<String>,
    pub git_tree: Option<String>,
    pub receipt_path: Option<String>,
    pub failure_reason: Option<String>,
}

impl CitationReport {
    pub fn passed(&self) -> bool {
        self.status == "pass"
    }

    pub fn to_value(&self) -> Value {
        let mut pairs = vec![
            ("schema_version".into(), Value::Int(1)),
            ("tool".into(), Value::String("chisel".into())),
            ("kind".into(), Value::String("proof_citation".into())),
            ("status".into(), Value::String(self.status.into())),
            ("passed".into(), Value::Bool(self.passed())),
            ("citation".into(), Value::String(self.citation.clone())),
            ("test_file".into(), Value::String(self.test_file.clone())),
            (
                "test_symbol".into(),
                Value::String(self.test_symbol.clone()),
            ),
            (
                "target_file".into(),
                Value::String(self.target_file.clone()),
            ),
            (
                "target_symbol".into(),
                Value::String(self.target_symbol.clone()),
            ),
            (
                "checks".into(),
                Value::object(vec![
                    (
                        "test_node_exists".into(),
                        Value::Bool(self.test_node_exists),
                    ),
                    (
                        "test_not_skipped".into(),
                        Value::Bool(self.test_not_skipped),
                    ),
                    (
                        "invokes_target_symbol".into(),
                        Value::Bool(self.invokes_target_symbol),
                    ),
                    (
                        "live_executed_count".into(),
                        Value::Int(self.live_executed_count as i64),
                    ),
                ]),
            ),
            (
                "failure_reason".into(),
                match &self.failure_reason {
                    Some(r) => Value::String(r.clone()),
                    None => Value::Null,
                },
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
        Value::object(pairs)
    }
}

/// Execute Law G5 3-link conjunctive proof-citation verification and write a
/// git-tree-stamped receipt under `.chisel/receipts/` (or `write_receipt`).
pub fn verify_citation(
    project_root: &Path,
    storage_dir: Option<&Path>,
    spec: &CitationSpec,
    receipt_path: Option<&Path>,
    write_receipt: Option<&Path>,
    allow_home_root: bool,
) -> CitationReport {
    let citation = spec.display_citation();
    let root = match validate_root_path(project_root, allow_home_root) {
        Ok(p) => fs::canonicalize(&p)
            .map(|c| strip_verbatim_prefix(&c))
            .unwrap_or(p),
        Err(e) => {
            return fail_citation(spec, e.to_string());
        }
    };

    let git_commit = git::head_commit_fast(&root);
    let git_tree = git::worktree_tree(&root, &[".chisel".to_string()]).map(|wt| wt.tree);
    let engine_opt = Engine::open(&root, storage_dir).ok();

    let test_abs =
        match crate::allowlist_sig::resolve_contained_read(&root, &spec.test_file, "test_file") {
            Ok(p) => p,
            Err(msg) => {
                return finalize_receipt(
                    &root,
                    storage_dir,
                    write_receipt,
                    CitationReport {
                        status: "fail",
                        citation,
                        test_file: spec.test_file.clone(),
                        test_symbol: spec.test_symbol.clone(),
                        target_file: spec.target_file.clone(),
                        target_symbol: spec.target_symbol.clone(),
                        test_node_exists: false,
                        test_not_skipped: false,
                        invokes_target_symbol: false,
                        live_executed_count: 0,
                        git_commit,
                        git_tree,
                        receipt_path: None,
                        failure_reason: Some(msg),
                    },
                );
            }
        };
    let Ok(test_text) = fs::read_to_string(&test_abs) else {
        return finalize_receipt(
            &root,
            storage_dir,
            write_receipt,
            CitationReport {
                status: "fail",
                citation,
                test_file: spec.test_file.clone(),
                test_symbol: spec.test_symbol.clone(),
                target_file: spec.target_file.clone(),
                target_symbol: spec.target_symbol.clone(),
                test_node_exists: false,
                test_not_skipped: false,
                invokes_target_symbol: false,
                live_executed_count: 0,
                git_commit,
                git_tree,
                receipt_path: None,
                failure_reason: Some(format!("test file '{}' not found", spec.test_file)),
            },
        );
    };

    let test_units = extract::extract_code_units_in(&spec.test_file, &test_text, None, false);
    let matched_test = find_matching_unit(&test_units, &spec.test_symbol)
        .filter(|u| is_executable_test_unit(&spec.test_file, u));

    let test_node_exists = matched_test.is_some();
    let test_not_skipped =
        matched_test.is_some_and(|u| !test_unit_is_skipped(&spec.test_file, &test_text, u));
    let invokes_target_symbol = matched_test.is_some_and(|u| {
        check_call_edge(&root, spec, &test_text, u, &test_units, engine_opt.as_ref())
    });

    let hint_buf = spec.receipt_hint.as_deref().map(PathBuf::from);
    let effective_receipt = receipt_path.or(hint_buf.as_deref());
    let live_executed_count = if test_not_skipped {
        check_live_receipt(
            &root,
            spec,
            effective_receipt,
            git_tree.as_deref(),
            engine_opt.as_ref(),
        )
    } else {
        0
    };

    let failure_reason = if !test_node_exists {
        Some(format!(
            "executable test node '{}::{}' not found",
            spec.test_file, spec.test_symbol
        ))
    } else if !test_not_skipped {
        Some(format!(
            "test '{}::{}' is marked skipped/ignored",
            spec.test_file, spec.test_symbol
        ))
    } else if !invokes_target_symbol {
        Some(format!(
            "test '{}::{}' does not invoke target '{}::{}'",
            spec.test_file, spec.test_symbol, spec.target_file, spec.target_symbol
        ))
    } else if live_executed_count == 0 {
        Some(format!(
            "no passing live test execution receipt (executed_count >= 1) found for '{}::{}'",
            spec.test_file, spec.test_symbol
        ))
    } else {
        None
    };

    let status = if failure_reason.is_none() {
        "pass"
    } else {
        "fail"
    };

    finalize_receipt(
        &root,
        storage_dir,
        write_receipt,
        CitationReport {
            status,
            citation,
            test_file: spec.test_file.clone(),
            test_symbol: spec.test_symbol.clone(),
            target_file: spec.target_file.clone(),
            target_symbol: spec.target_symbol.clone(),
            test_node_exists,
            test_not_skipped,
            invokes_target_symbol,
            live_executed_count,
            git_commit,
            git_tree,
            receipt_path: None,
            failure_reason,
        },
    )
}

fn finalize_receipt(
    repo_root: &Path,
    storage_dir: Option<&Path>,
    explicit_dest: Option<&Path>,
    mut report: CitationReport,
) -> CitationReport {
    let raw_dest = match explicit_dest {
        Some(p) => p.to_string_lossy().into_owned(),
        None => {
            let digest = sha256_hex(report.citation.as_bytes());
            format!("receipts/proof-cite-{}.json", &digest[..16])
        }
    };
    let dest = match crate::allowlist_sig::resolve_contained_receipt_write(
        repo_root,
        storage_dir,
        &raw_dest,
    ) {
        Ok(safe) => safe,
        Err(msg) => {
            report.status = "fail";
            report.failure_reason = Some(msg);
            report.receipt_path = None;
            return report;
        }
    };
    if let Some(parent) = dest.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let rel_or_abs = dest
        .strip_prefix(repo_root)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| dest.to_string_lossy().replace('\\', "/"));
    report.receipt_path = Some(rel_or_abs);
    if let Ok(text) = json::to_string_pretty(&report.to_value()) {
        let _ = fs::write(&dest, text);
    }
    report
}

pub fn find_matching_unit<'a>(units: &'a [CodeUnit], symbol: &str) -> Option<&'a CodeUnit> {
    let bare = symbol.rsplit([':', '.']).next().unwrap_or(symbol);
    units.iter().find(|u| {
        u.name == symbol
            || u.name == bare
            || u.name.ends_with(&format!(".{bare}"))
            || u.name.ends_with(&format!("::{bare}"))
    })
}

pub fn is_executable_test_unit(test_file: &str, unit: &CodeUnit) -> bool {
    if unit.unit_type == "test_case" || unit.unit_type == "test_suite" {
        return true;
    }
    let bare = unit.name.rsplit('.').next().unwrap_or(&unit.name);
    looks_like_test(test_file)
        && matches!(
            unit.unit_type.as_str(),
            "function" | "async_function" | "method"
        )
        && (bare.starts_with("test_")
            || bare.starts_with("Test")
            || bare.ends_with("_test")
            || extract::is_test_name(bare, extract::framework_for(test_file, "").unwrap_or("")))
}

fn fail_citation(spec: &CitationSpec, reason: String) -> CitationReport {
    CitationReport {
        status: "fail",
        citation: spec.display_citation(),
        test_file: spec.test_file.clone(),
        test_symbol: spec.test_symbol.clone(),
        target_file: spec.target_file.clone(),
        target_symbol: spec.target_symbol.clone(),
        test_node_exists: false,
        test_not_skipped: false,
        invokes_target_symbol: false,
        live_executed_count: 0,
        git_commit: None,
        git_tree: None,
        receipt_path: None,
        failure_reason: Some(reason),
    }
}
