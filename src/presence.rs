//! Law G6 comment-and-string-stripped positive presence checks (`chisel check-presence`).
//!
//! First principles: line-oriented regexes over raw source text suffer a fatal asymmetry on
//! positive structural checks — a dead comment (`// guard_fn()`) or string literal
//! (`"guard_fn()"`) satisfies raw grep without executing a guard at runtime. Running presence
//! checks strictly over `crate::syntax::strip_source` eliminates comment/docstring/string
//! decoys and reports `comment_or_string_decoys_ignored` so evasion attempts stay visible.

use crate::json::Value;
use crate::syntax::{strip_source, StripMode};
use crate::velum::git_union::{DenominatorAccounting, DENOMINATOR_SOURCE};
use crate::velum::root::validate_root_path;
use std::fs;
use std::path::Path;

/// One verified match inside the kept token stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresenceMatch {
    pub file: String,
    pub line: usize,
    pub token_span: String,
}

impl PresenceMatch {
    pub fn to_value(&self) -> Value {
        Value::object(vec![
            ("file".into(), Value::String(self.file.clone())),
            ("line".into(), Value::Int(self.line as i64)),
            ("token_span".into(), Value::String(self.token_span.clone())),
        ])
    }
}

/// Complete report for `chisel check-presence`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresenceReport {
    pub status: &'static str,
    pub mode: StripMode,
    pub required: Vec<String>,
    pub missing: Vec<String>,
    pub matches: Vec<PresenceMatch>,
    pub comment_or_string_decoys_ignored: usize,
    pub denominator: DenominatorAccounting,
    pub error: Option<String>,
}

impl PresenceReport {
    pub fn passed(&self) -> bool {
        self.status == "pass"
    }

    pub fn to_value(&self) -> Value {
        let mut pairs = vec![
            ("schema_version".into(), Value::Int(1)),
            ("status".into(), Value::String(self.status.into())),
            ("mode".into(), Value::String(self.mode.as_str().into())),
            (
                "required".into(),
                Value::Array(self.required.iter().cloned().map(Value::String).collect()),
            ),
            (
                "missing".into(),
                Value::Array(self.missing.iter().cloned().map(Value::String).collect()),
            ),
            (
                "matches".into(),
                Value::Array(self.matches.iter().map(PresenceMatch::to_value).collect()),
            ),
            (
                "comment_or_string_decoys_ignored".into(),
                Value::Int(self.comment_or_string_decoys_ignored as i64),
            ),
            (
                "denominator".into(),
                crate::warm::velum_json_to_value(&self.denominator.to_json())
                    .get("denominator")
                    .cloned()
                    .unwrap_or(Value::Null),
            ),
            (
                "subprocess_exit_code".into(),
                Value::Int(i64::from(self.denominator.subprocess_exit_code)),
            ),
        ];
        if let Some(err) = &self.error {
            pairs.push(("error".into(), Value::String(err.clone())));
        }
        Value::object(pairs)
    }
}

fn count_non_overlapping(hay: &str, needle: &str) -> usize {
    if needle.is_empty() {
        return 0;
    }
    let mut count = 0usize;
    let mut from = 0usize;
    while let Some(rel) = hay[from..].find(needle) {
        count += 1;
        from += rel + needle.len();
    }
    count
}

fn fail_report(
    mode: StripMode,
    required: Vec<String>,
    error: String,
    scanned: usize,
    skipped: usize,
) -> PresenceReport {
    PresenceReport {
        status: "fail",
        mode,
        missing: required.clone(),
        required,
        matches: Vec::new(),
        comment_or_string_decoys_ignored: 0,
        denominator: DenominatorAccounting {
            source: DENOMINATOR_SOURCE,
            scanned_file_count: scanned,
            skipped_file_count: skipped,
            skipped_rule_count: 0,
            subprocess_exit_code: 0,
            headers_included: true,
            tests_and_gates_included: true,
        },
        error: Some(error),
    }
}

/// Evaluate Law G6 positive presence requirements over `files` inside `project_root`.
pub fn check_presence(
    project_root: &Path,
    files: &[String],
    required: &[String],
    mode: StripMode,
    allow_home_root: bool,
) -> PresenceReport {
    let req_clean: Vec<String> = required
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if req_clean.is_empty() {
        return fail_report(
            mode,
            req_clean,
            "missing required pattern (--require)".into(),
            0,
            0,
        );
    }
    let root = match validate_root_path(project_root, allow_home_root) {
        Ok(r) => fs::canonicalize(&r).unwrap_or(r),
        Err(e) => return fail_report(mode, req_clean, e.to_string(), 0, 0),
    };
    let canon_root = crate::velum::root::strip_verbatim_prefix(&root);
    let mut matches = Vec::new();
    let mut found_req = vec![false; req_clean.len()];
    let mut decoys = 0usize;
    let mut scanned = 0usize;
    let mut skipped = 0usize;
    let mut first_err: Option<String> = None;

    for raw_file in files {
        let trimmed = raw_file.trim();
        if trimmed.is_empty() {
            continue;
        }
        let candidate =
            match crate::allowlist_sig::resolve_contained_read(&canon_root, trimmed, trimmed) {
                Ok(p) => p,
                Err(e) => {
                    skipped += 1;
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                    continue;
                }
            };
        let text = match fs::read_to_string(&candidate) {
            Ok(t) => t,
            Err(e) => {
                skipped += 1;
                if first_err.is_none() {
                    first_err = Some(format!("non-UTF-8 or unreadable file {trimmed}: {e}"));
                }
                continue;
            }
        };
        scanned += 1;
        let rel = candidate
            .strip_prefix(&canon_root)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| trimmed.replace('\\', "/"));
        let stripped = strip_source(&rel, &text, mode);

        for (req_idx, needle) in req_clean.iter().enumerate() {
            for (line_idx, line) in stripped.kept.lines().enumerate() {
                if line.contains(needle.as_str()) {
                    found_req[req_idx] = true;
                    matches.push(PresenceMatch {
                        file: rel.clone(),
                        line: line_idx + 1,
                        token_span: needle.clone(),
                    });
                }
            }
            decoys += count_non_overlapping(&stripped.stripped_only, needle);
        }
    }

    let missing: Vec<String> = req_clean
        .iter()
        .enumerate()
        .filter_map(|(idx, r)| (!found_req[idx]).then_some(r.clone()))
        .collect();
    let denominator = DenominatorAccounting {
        source: DENOMINATOR_SOURCE,
        scanned_file_count: scanned,
        skipped_file_count: skipped,
        skipped_rule_count: 0,
        subprocess_exit_code: 0,
        headers_included: true,
        tests_and_gates_included: true,
    };
    let status = if denominator.is_valid() && missing.is_empty() {
        "pass"
    } else {
        "fail"
    };
    let error = first_err.or_else(|| {
        denominator
            .fail_closed_reason()
            .map(|r| format!("Law G4 fail-closed: {r}"))
    });
    PresenceReport {
        status,
        mode,
        required: req_clean,
        missing,
        matches,
        comment_or_string_decoys_ignored: decoys,
        denominator,
        error,
    }
}
