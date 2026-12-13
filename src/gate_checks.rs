//! 5-state honest tool ledger (Contract 1), diff-scoped raw-text suppression guard (IDEA-12 C1),
//! and monotonic legacy warning burn-down ceilings (PA-02 #103).
//!
//! First principles: verification evidence must fail closed rather than silently equating
//! missing/unrun tools or suppressed checks with a green pass.

use crate::json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Exact Contract 1 5-state honest tool ledger status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolStatus {
    Pass,
    Fail,
    NotInstalled,
    UnsupportedEnv,
    NotRun,
}

impl ToolStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Fail => "FAIL",
            Self::NotInstalled => "NOT_INSTALLED",
            Self::UnsupportedEnv => "UNSUPPORTED_ENV",
            Self::NotRun => "NOT_RUN",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "PASS" => Some(Self::Pass),
            "FAIL" => Some(Self::Fail),
            "NOT_INSTALLED" => Some(Self::NotInstalled),
            "UNSUPPORTED_ENV" => Some(Self::UnsupportedEnv),
            "NOT_RUN" => Some(Self::NotRun),
            _ => None,
        }
    }
}

/// One Contract 1 `tool_ledger` entry with single-line length-bounded fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolLedgerEntry {
    pub tool: String,
    pub status: ToolStatus,
    pub evidence: String,
}

impl ToolLedgerEntry {
    pub fn new(tool: impl AsRef<str>, status: ToolStatus, evidence: impl AsRef<str>) -> Self {
        Self {
            tool: single_line_cap(tool.as_ref(), 120, "unknown"),
            status,
            evidence: single_line_cap(evidence.as_ref(), 300, "no evidence recorded"),
        }
    }

    pub fn to_value(&self) -> Value {
        Value::object(vec![
            ("tool".into(), Value::String(self.tool.clone())),
            ("status".into(), Value::String(self.status.as_str().into())),
            ("evidence".into(), Value::String(self.evidence.clone())),
        ])
    }
}

pub fn ledger_to_value(entries: &[ToolLedgerEntry]) -> Value {
    Value::Array(entries.iter().map(ToolLedgerEntry::to_value).collect())
}

fn single_line_cap(raw: &str, max_chars: usize, fallback: &str) -> String {
    let mut out = String::new();
    let mut prev_space = false;
    for ch in raw.trim().chars() {
        let c = if matches!(ch, '\n' | '\r' | '\t') {
            ' '
        } else {
            ch
        };
        if c == ' ' {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(c);
            prev_space = false;
        }
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        return fallback.to_string();
    }
    trimmed.chars().take(max_chars).collect()
}

/// One IDEA-12 Control 1 raw-text suppression hit discovered in added diff lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuppressionHit {
    pub file: String,
    pub line: usize,
    pub pattern: &'static str,
    pub snippet: String,
}

impl SuppressionHit {
    pub fn to_value(&self) -> Value {
        Value::object(vec![
            ("file".into(), Value::String(self.file.clone())),
            ("line".into(), Value::Int(self.line as i64)),
            ("pattern".into(), Value::String(self.pattern.into())),
            ("snippet".into(), Value::String(self.snippet.clone())),
        ])
    }
}

const LITERAL_SUPPRESSION_PATTERNS: [(&str, &str); 11] = [
    ("type: ignore", "type: ignore"),
    ("@ts-ignore", "@ts-ignore"),
    ("@ts-expect-error", "@ts-expect-error"),
    ("eslint-disable", "eslint-disable"),
    ("//nolint", "//nolint"),
    ("// nolint", "//nolint"),
    ("NOLINT", "NOLINT"),
    (".skip(", ".skip("),
    ("@pytest.mark.skip", "@pytest.mark.skip"),
    ("t.Skip", "t.Skip"),
    ("--no-verify", "--no-verify"),
];

/// Detect Rust `#[allow(...)]` and `#[ignore...]` attributes (including inner `#![...]`
/// forms and arbitrary internal horizontal whitespace that rustc accepts).
fn match_rust_attr_suppressions(line: &str) -> (bool, bool) {
    let mut has_allow = false;
    let mut has_ignore = false;
    for (idx, _) in line.match_indices('#') {
        let rest = line[idx + 1..].trim_start_matches([' ', '\t']);
        let rest = rest
            .strip_prefix('!')
            .map(|s| s.trim_start_matches([' ', '\t']))
            .unwrap_or(rest);
        let Some(rest) = rest.strip_prefix('[') else {
            continue;
        };
        let rest = rest.trim_start_matches([' ', '\t']);
        if let Some(after) = rest.strip_prefix("allow") {
            if after.trim_start_matches([' ', '\t']).starts_with('(') {
                has_allow = true;
            }
        } else if let Some(after) = rest.strip_prefix("ignore") {
            let after = after.trim_start_matches([' ', '\t']);
            if after.starts_with(']') || after.starts_with('=') || after.starts_with('(') {
                has_ignore = true;
            }
        }
    }
    (has_allow, has_ignore)
}

/// Detect case-insensitive `# noqa` / `#noqa` comments (ruff/flake8) with a word boundary.
fn has_noqa(lower: &str) -> bool {
    for (idx, _) in lower.match_indices('#') {
        let rest = lower[idx + 1..].trim_start_matches([' ', '\t']);
        if let Some(after) = rest.strip_prefix("noqa") {
            let boundary_ok = after
                .as_bytes()
                .first()
                .is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'_');
            if boundary_ok {
                return true;
            }
        }
    }
    false
}

/// Collect every distinct suppression directive present on a single added line so multiple
/// bypass directives on one line cannot mask each other.
fn match_suppressions(line: &str) -> Vec<&'static str> {
    let mut matched = Vec::new();
    let mut push_unique = |label: &'static str| {
        if !matched.contains(&label) {
            matched.push(label);
        }
    };

    let (has_allow, has_ignore) = match_rust_attr_suppressions(line);
    if has_allow {
        push_unique("#[allow(");
    }
    if has_ignore {
        push_unique("#[ignore]");
    }

    let lower = line.to_ascii_lowercase();
    if has_noqa(&lower) {
        push_unique("# noqa");
    }

    // Avoid counting `@pytest.mark.skip(` as a second `.skip(` hit while still matching both
    // if an unrelated `.skip(` also appears on the same line.
    let without_pytest_skip = line.replace("@pytest.mark.skip(", "");
    for &(needle, label) in &LITERAL_SUPPRESSION_PATTERNS {
        let haystack = if needle == ".skip(" {
            without_pytest_skip.as_str()
        } else {
            line
        };
        if haystack.contains(needle) {
            push_unique(label);
        }
    }

    if lower.contains("gitleaks:allow") {
        push_unique("gitleaks:allow");
    }

    matched
}

/// Parse added lines with 1-based new-file line numbers from one file's unified diff section.
pub fn added_lines_from_section(section: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut new_line = 0usize;
    for line in section.lines() {
        if let Some(rest) = line.strip_prefix("@@ ") {
            if let Some(plus) = rest.find('+') {
                let tail = &rest[plus + 1..];
                let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
                new_line = digits.parse::<usize>().unwrap_or(1);
            }
            continue;
        }
        if line.starts_with("+++ ") || line.starts_with("--- ") || line.starts_with("diff --git ") {
            continue;
        }
        if let Some(added) = line.strip_prefix('+') {
            let line_no = if new_line == 0 { 1 } else { new_line };
            out.push((line_no, added.to_string()));
            new_line = line_no + 1;
        } else if line.starts_with(' ') && new_line > 0 {
            new_line += 1;
        }
    }
    out
}

/// Scan unified diff sections and untracked text files for newly added suppression directives.
pub fn scan_diff_suppressions(
    sections: &BTreeMap<String, String>,
    untracked_contents: &[(String, String)],
) -> Vec<SuppressionHit> {
    let mut hits = Vec::new();
    for (file, section) in sections {
        for (line_no, text) in added_lines_from_section(section) {
            for pattern in match_suppressions(&text) {
                hits.push(SuppressionHit {
                    file: file.clone(),
                    line: line_no,
                    pattern,
                    snippet: single_line_cap(&text, 160, pattern),
                });
            }
        }
    }
    for (file, content) in untracked_contents {
        if content.as_bytes().contains(&0) {
            continue;
        }
        for (idx, line) in content.lines().enumerate() {
            for pattern in match_suppressions(line) {
                hits.push(SuppressionHit {
                    file: file.clone(),
                    line: idx + 1,
                    pattern,
                    snippet: single_line_cap(line, 160, pattern),
                });
            }
        }
    }
    hits
}

/// Result of evaluating a PA-02 #103 monotonic legacy warning burn-down ceiling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarningCeilingOutcome {
    pub scope: String,
    pub status: &'static str,
    pub previous_ceiling: Option<u64>,
    pub new_ceiling: u64,
    pub observed: u64,
    pub passed: bool,
}

impl WarningCeilingOutcome {
    pub fn to_value(&self) -> Value {
        let mut pairs = vec![
            ("scope".into(), Value::String(self.scope.clone())),
            ("status".into(), Value::String(self.status.into())),
            ("observed".into(), Value::Int(self.observed as i64)),
            ("ceiling".into(), Value::Int(self.new_ceiling as i64)),
            ("passed".into(), Value::Bool(self.passed)),
        ];
        if let Some(prev) = self.previous_ceiling {
            pairs.push(("previous_ceiling".into(), Value::Int(prev as i64)));
        }
        let ledger = ToolLedgerEntry::new(
            format!("warning_ceiling:{}", self.scope),
            if self.passed {
                ToolStatus::Pass
            } else {
                ToolStatus::Fail
            },
            match self.previous_ceiling {
                Some(prev) if !self.passed => format!(
                    "observed {} warnings > ceiling {} (burn-down regression)",
                    self.observed, prev
                ),
                Some(prev) if self.observed < prev => {
                    format!("ratcheted warning ceiling {} -> {}", prev, self.new_ceiling)
                }
                Some(prev) => {
                    format!(
                        "held warning ceiling at {} ({} observed)",
                        prev, self.observed
                    )
                }
                None => format!("initialized warning ceiling at {}", self.new_ceiling),
            },
        );
        pairs.push(("tool_ledger".into(), ledger_to_value(&[ledger])));
        Value::object(pairs)
    }
}

/// Strictly monotonic warning burn-down evaluation: initializes when absent, ratchets downward
/// when observed < ceiling, holds when equal, and fails closed without raising when observed > ceiling.
pub fn evaluate_warning_ceiling(
    scope: &str,
    previous: Option<u64>,
    observed: u64,
) -> WarningCeilingOutcome {
    match previous {
        None => WarningCeilingOutcome {
            scope: scope.to_string(),
            status: "initialized",
            previous_ceiling: None,
            new_ceiling: observed,
            observed,
            passed: true,
        },
        Some(prev) if observed > prev => WarningCeilingOutcome {
            scope: scope.to_string(),
            status: "regressed",
            previous_ceiling: Some(prev),
            new_ceiling: prev,
            observed,
            passed: false,
        },
        Some(prev) if observed < prev => WarningCeilingOutcome {
            scope: scope.to_string(),
            status: "ratcheted",
            previous_ceiling: Some(prev),
            new_ceiling: observed,
            observed,
            passed: true,
        },
        Some(prev) => WarningCeilingOutcome {
            scope: scope.to_string(),
            status: "held",
            previous_ceiling: Some(prev),
            new_ceiling: prev,
            observed,
            passed: true,
        },
    }
}

/// Count individual compiler/linter warning diagnostics in captured build/test output.
pub fn count_compiler_warnings(output: &str) -> u64 {
    let mut count = 0u64;
    for raw in output.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("warning:") && line.contains(" generated ") && line.contains(" warning")
        {
            continue;
        }
        if line.starts_with("warning:")
            || line.starts_with("warning[")
            || line.contains(": warning:")
            || line.contains(": warning ")
        {
            count += 1;
        }
    }
    count
}

fn ident_prefix(s: &str) -> Option<String> {
    let name: String = s
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    if name.is_empty() || name.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        None
    } else {
        Some(name)
    }
}

/// Extract a public/exported symbol name declared on a single source line.
pub fn public_symbol_on_line(file: &str, line: &str) -> Option<String> {
    let trimmed = line.trim();
    if file.ends_with(".rs") {
        let rest = trimmed.strip_prefix("pub ")?;
        const KWS: [&str; 11] = [
            "async unsafe fn ",
            "unsafe fn ",
            "async fn ",
            "const fn ",
            "fn ",
            "struct ",
            "enum ",
            "trait ",
            "type ",
            "const ",
            "static ",
        ];
        return KWS
            .iter()
            .find_map(|kw| rest.strip_prefix(kw).and_then(ident_prefix));
    }
    if file.ends_with(".py") {
        if line.starts_with([' ', '\t']) {
            return None;
        }
        return ["async def ", "def ", "class "]
            .iter()
            .find_map(|kw| line.strip_prefix(kw).and_then(ident_prefix))
            .filter(|n| !n.starts_with('_'));
    }
    if matches!(
        file.rsplit('.').next(),
        Some("ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs")
    ) {
        let rest = trimmed.strip_prefix("export ")?;
        let rest = rest.strip_prefix("default ").unwrap_or(rest);
        const KWS: [&str; 8] = [
            "async function ",
            "function ",
            "class ",
            "const ",
            "let ",
            "interface ",
            "type ",
            "enum ",
        ];
        return KWS
            .iter()
            .find_map(|kw| rest.strip_prefix(kw).and_then(ident_prefix));
    }
    if file.ends_with(".go") {
        let cand = trimmed
            .strip_prefix("func ")
            .filter(|a| !a.starts_with('('))
            .or_else(|| trimmed.strip_prefix("type "));
        return cand
            .and_then(ident_prefix)
            .filter(|n| n.chars().next().is_some_and(|c| c.is_ascii_uppercase()));
    }
    None
}

/// Partition touched public symbols in a unified diff section into `(removed, modified)`.
pub fn diff_public_symbols(
    file: &str,
    section: &str,
    live_text: &str,
    changed_units: &[String],
) -> (Vec<String>, Vec<String>) {
    let live_public: BTreeSet<String> = live_text
        .lines()
        .filter_map(|l| public_symbol_on_line(file, l))
        .collect();
    let mut removed = Vec::new();
    let mut modified = Vec::new();
    let push_u = |v: &mut Vec<String>, s: String| {
        if !v.contains(&s) {
            v.push(s);
        }
    };
    for line in section.lines() {
        if line.starts_with("--- ") || line.starts_with("+++ ") || line.starts_with("@@ ") {
            continue;
        }
        if let Some(body) = line.strip_prefix('-') {
            if let Some(sym) = public_symbol_on_line(file, body) {
                if live_public.contains(&sym) {
                    push_u(&mut modified, sym);
                } else {
                    push_u(&mut removed, sym);
                }
            }
        } else if let Some(body) = line.strip_prefix('+') {
            if let Some(sym) = public_symbol_on_line(file, body) {
                push_u(&mut modified, sym);
            }
        }
    }
    for unit in changed_units {
        let bare = unit.rsplit('.').next().unwrap_or(unit);
        if live_public.contains(bare) {
            push_u(&mut modified, bare.to_string());
        }
    }
    (removed, modified)
}
