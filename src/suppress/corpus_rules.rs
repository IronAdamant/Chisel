//! Law G1 whole-corpus rule helpers and `sgconfig.yml` `testConfigs` carve-out guard.
//!
//! Extracted from `corpus.rs` to keep both modules focused and `<500` executable code LOC.

use crate::runner_gate_rules::is_canonical_runner;
use std::fs;
use std::path::Path;

/// Outcome of the pre-AST raw UTF-8 line check for inline suppression directives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PreAstOutcome {
    Violation(&'static str, &'static str),
    ReasonedAllow,
}

const REM_IGNORE: &str = "Remove inline suppression directive; fix the underlying defect or use a signed .sigillum/allowlist.json entry.";
const REM_AST_GREP: &str = "ast-grep-ignore is unconditionally banned outside sgconfig.yml testConfigs YAML fixtures (Law G1).";

const FORBIDDEN_CARVE_PREFIXES: &[&str] = &[
    ".github",
    ".gitlab",
    ".circleci",
    ".buildkite",
    ".azure-pipelines",
    ".sigillum",
    ".chisel",
    ".adsertio",
    ".trammel",
    ".probatio",
    ".git",
    ".githooks",
    ".husky",
    "scripts",
    "ci",
    "deploy",
    "build",
    "release",
    "tests",
    "gates",
];

fn has_forbidden_carve_segment(lower: &str) -> bool {
    lower
        .split('/')
        .any(|seg| FORBIDDEN_CARVE_PREFIXES.contains(&seg))
}

fn is_forbidden_carve_dir(dir: &str) -> bool {
    let lower = dir.to_ascii_lowercase();
    if lower.is_empty()
        || lower == "."
        || lower.starts_with('/')
        || lower
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return true;
    }
    has_forbidden_carve_segment(&lower)
}

/// Extract declarative `testConfigs` directory prefixes from `sgconfig.yml` / `sgconfig.yaml`.
/// Refuses CI/workflow, VCS, tool-state, and runner directories so `sgconfig.yml` can never
/// carve out `.github/workflows/**` or build/CI scripts.
pub(super) fn parse_sgconfig_test_configs(repo_root: &Path) -> Vec<String> {
    let text = fs::read_to_string(repo_root.join("sgconfig.yml"))
        .or_else(|_| fs::read_to_string(repo_root.join("sgconfig.yaml")))
        .unwrap_or_default();
    if text.is_empty() {
        return Vec::new();
    }
    let mut dirs = Vec::new();
    let mut in_section = false;
    let mut push_clean = |raw_item: &str| {
        let clean = raw_item
            .trim()
            .trim_matches(['"', '\''])
            .replace('\\', "/")
            .trim_start_matches("./")
            .trim_end_matches('/')
            .to_string();
        if !is_forbidden_carve_dir(&clean) {
            dirs.push(clean);
        }
    };
    for raw in text.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("testConfigs:") {
            let rest = rest.trim();
            if rest.starts_with('[') && rest.ends_with(']') {
                for item in rest[1..rest.len() - 1].split(',') {
                    push_clean(item);
                }
                in_section = false;
            } else {
                in_section = true;
            }
            continue;
        }
        if in_section {
            if let Some(item) = trimmed.strip_prefix('-') {
                push_clean(item);
            } else if !raw.starts_with([' ', '\t']) {
                in_section = false;
            }
        }
    }
    dirs
}

/// Strictly narrow Law G1 carve-out: declarative YAML files under non-CI `sgconfig.yml`
/// `testConfigs`. CI workflows (`.github/workflows/**`), canonical runners, executable
/// `tests/**`, `gates/**`, and C/C++ headers are NEVER carved out.
pub fn is_sgconfig_test_yaml(rel_path: &str, test_config_dirs: &[String]) -> bool {
    let norm = rel_path.replace('\\', "/");
    let lower = norm.to_ascii_lowercase();
    if !(lower.ends_with(".yml") || lower.ends_with(".yaml")) {
        return false;
    }
    if is_canonical_runner(&norm)
        || matches!(
            lower.as_str(),
            "sgconfig.yml"
                | "sgconfig.yaml"
                | ".gitlab-ci.yml"
                | "azure-pipelines.yml"
                | "azure-pipelines.yaml"
        )
        || has_forbidden_carve_segment(&lower)
    {
        return false;
    }
    test_config_dirs.iter().any(|dir| {
        !is_forbidden_carve_dir(dir) && (norm == *dir || norm.starts_with(&format!("{dir}/")))
    })
}

/// Stop comment-rationale scanning at the closing `*/` of a block comment so
/// subsequent executable code on the same line can never satisfy `why:` / `--`.
fn truncate_at_block_comment_end(s: &str) -> &str {
    s.split_once("*/").map(|(before, _)| before).unwrap_or(s)
}

fn has_nonempty_why_prose(after_cue: &str) -> bool {
    let mut s = truncate_at_block_comment_end(after_cue).trim();
    loop {
        let trimmed = s.trim_start_matches([':', '-', '/', '#', '*', ' ', '\t']);
        let lower = trimmed.to_ascii_lowercase();
        if let Some(rest) = ["why:", "reason:", "because ", "why "]
            .iter()
            .find_map(|p| lower.starts_with(p).then(|| &trimmed[p.len()..]))
        {
            s = rest.trim();
            continue;
        }
        if matches!(lower.as_str(), "why" | "reason" | "because") {
            return false;
        }
        s = trimmed;
        break;
    }
    let mut alpha_count = 0usize;
    let mut first_alpha: Option<char> = None;
    let mut has_distinct_alpha = false;
    for ch in s.chars() {
        if ch.is_alphabetic() {
            alpha_count += 1;
            let norm = ch.to_lowercase().next().unwrap_or(ch);
            match first_alpha {
                None => first_alpha = Some(norm),
                Some(prev) if prev != norm => has_distinct_alpha = true,
                _ => {}
            }
        }
    }
    alpha_count >= 3 && has_distinct_alpha
}

fn earliest_why_pos(tail: &str) -> Option<usize> {
    let scoped = truncate_at_block_comment_end(tail);
    let lower = scoped.to_ascii_lowercase();
    let mut best: Option<usize> = None;
    for needle in [" -- ", "why:", "reason:", "because ", "// why", "# why"] {
        for (pos, _) in lower.match_indices(needle) {
            if has_nonempty_why_prose(&scoped[pos + needle.len()..]) {
                best = Some(best.map_or(pos, |cur| cur.min(pos)));
                break;
            }
        }
    }
    if lower.trim_start().starts_with("-- ") {
        if let Some(pos) = lower.find("-- ") {
            if has_nonempty_why_prose(&scoped[pos + 3..]) {
                best = Some(best.map_or(pos, |cur| cur.min(pos)));
            }
        }
    }
    best
}

fn is_valid_rule_token(tok: &str) -> bool {
    if tok.is_empty() || tok.contains('*') {
        return false;
    }
    if tok.ends_with('-') || tok.ends_with('.') || tok.ends_with('/') {
        return false;
    }
    let starts_valid = tok
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric() || c == '@');
    if !starts_valid || !tok.chars().any(|c| c.is_ascii_alphanumeric()) {
        return false;
    }
    let lower = tok.to_ascii_lowercase();
    !matches!(
        lower.as_str(),
        "all"
            | "any"
            | "why"
            | "reason"
            | "because"
            | "noqa"
            | "nolint"
            | "nolintnextline"
            | "nolintbegin"
            | "type"
            | "ignore"
            | "nosec"
            | "eslint-disable"
            | "eslint-disable-next-line"
            | "eslint-disable-line"
            | "@ts-ignore"
            | "@ts-expect-error"
            | "@ts-nocheck"
    )
}

fn is_valid_rule_list(raw: &str) -> bool {
    let cleaned = raw.trim().trim_matches([':', '=', '(', ')', '[', ']', ',']);
    if cleaned.is_empty() || cleaned.contains('*') {
        return false;
    }
    let mut count = 0usize;
    for part in cleaned.split([',', ' ', '\t']) {
        let tok = part.trim().trim_matches(['"', '\'', '(', ')', '[', ']']);
        if tok.is_empty() {
            continue;
        }
        if !is_valid_rule_token(tok) {
            return false;
        }
        count += 1;
    }
    count > 0
}

/// Single-line narrow suppression exception check (non-mechanical-gate linters only):
/// requires an explicit non-wildcard rule identifier BEFORE an adjacent prose WHY
/// explanation (`-- ...`, `why:`, `reason:`, `because`), bounded by `*/`.
pub(super) fn has_rule_id_and_why(tail: &str) -> bool {
    let trimmed = truncate_at_block_comment_end(tail).trim();
    if trimmed.is_empty() {
        return false;
    }
    let Some(why_at) = earliest_why_pos(trimmed) else {
        return false;
    };
    let before_why = trimmed[..why_at].trim_start_matches([':', '=', '(', '[', ' ', '\t']);
    is_valid_rule_list(before_why)
}

fn has_bracketed_rule_and_why(tail: &str, open: char, close: char) -> bool {
    let scoped = truncate_at_block_comment_end(tail);
    let trimmed = scoped.trim_start();
    let Some(rest) = trimmed.strip_prefix(open) else {
        return false;
    };
    let Some((inner, after)) = rest.split_once(close) else {
        return false;
    };
    is_valid_rule_list(inner) && earliest_why_pos(after).is_some()
}

/// Evaluate whether a Pass-2 `Kind::LintComment` marker carries BOTH a specific rule ID
/// (after stripping the marker keyword itself) AND a prose rationale.
/// Rejects blanket `# noqa`, `# noqa: ALL`, `# type: ignore`, `//nolint:all`,
/// `// NOLINT(bugprone-*)`, `// @ts-nocheck`, `# mypy: ignore-errors`, `# pylint: disable=all`,
/// `# pyright: ignore`, and bare `# nosec`.
pub(super) fn lint_comment_has_rule_and_why(mark: &str) -> bool {
    let trimmed = truncate_at_block_comment_end(mark).trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("@ts-ignore") || lower.starts_with("@ts-nocheck") {
        return false;
    }
    if let Some(tail) = strip_prefix_ci(trimmed, "@ts-expect-error") {
        return has_rule_id_and_why(tail);
    }
    if let Some(tail) = strip_prefix_ci(trimmed, "eslint-disable-next-line")
        .or_else(|| strip_prefix_ci(trimmed, "eslint-disable-line"))
    {
        return has_rule_id_and_why(tail);
    }
    if lower.starts_with("eslint-disable") {
        return false;
    }
    if let Some(tail) =
        strip_prefix_ci(trimmed, "nolintnextline").or_else(|| strip_prefix_ci(trimmed, "nolint"))
    {
        if lower.starts_with("nolintbegin") {
            return false;
        }
        if let Some(after_colon) = tail.strip_prefix(':') {
            return has_rule_id_and_why(after_colon);
        }
        return has_bracketed_rule_and_why(tail, '(', ')');
    }
    let after_tool = strip_prefix_ci(trimmed, "ruff:")
        .or_else(|| strip_prefix_ci(trimmed, "flake8:"))
        .map(str::trim_start)
        .unwrap_or(trimmed);
    if let Some(tail) = strip_prefix_ci(after_tool, "noqa") {
        let Some(after_colon) = tail.trim_start().strip_prefix(':') else {
            return false;
        };
        return has_rule_id_and_why(after_colon);
    }
    if let Some(after_type) = strip_prefix_ci(trimmed, "type:") {
        if let Some(tail) = strip_prefix_ci(after_type.trim_start(), "ignore") {
            return has_bracketed_rule_and_why(tail, '[', ']');
        }
    }
    if let Some(after_pyright) = strip_prefix_ci(trimmed, "pyright:") {
        if let Some(tail) = strip_prefix_ci(after_pyright.trim_start(), "ignore") {
            return has_bracketed_rule_and_why(tail, '[', ']');
        }
    }
    if let Some(after_pylint) = strip_prefix_ci(trimmed, "pylint:") {
        if let Some(tail) = strip_prefix_ci(after_pylint.trim_start(), "disable") {
            let Some(after_sep) = tail
                .trim_start()
                .strip_prefix('=')
                .or_else(|| tail.trim_start().strip_prefix(':'))
            else {
                return false;
            };
            return has_rule_id_and_why(after_sep);
        }
    }
    if let Some(after_mypy) = strip_prefix_ci(trimmed, "mypy:") {
        let rest = after_mypy.trim_start();
        if strip_prefix_ci(rest, "ignore-errors").is_some() {
            return false;
        }
        if let Some(tail) = strip_prefix_ci(rest, "disable-error-code") {
            let Some(after_eq) = tail.trim_start().strip_prefix('=') else {
                return false;
            };
            return has_rule_id_and_why(after_eq);
        }
    }
    if let Some(tail) = strip_prefix_ci(trimmed, "nosec") {
        return has_rule_id_and_why(tail);
    }
    false
}

/// True when a Pass-2 `Kind::LintComment` mark belongs to a marker family already
/// evaluated by Pass 1 on the same line (preventing duplicate reports without shadowing
/// unrelated markers like `#[ignore]`, `gitleaks:allow`, `# noqa`, etc.).
pub(super) fn is_pass1_lint_marker(mark: &str) -> bool {
    let lower = mark.trim().to_ascii_lowercase();
    lower.starts_with("nolint")
        || lower.starts_with("eslint-disable")
        || lower.starts_with("@ts-ignore")
        || lower.starts_with("@ts-nocheck")
}

/// Find flexible `#\s*shellcheck\s+disable` directives on `line`, returning the tail
/// immediately after `disable`.
fn find_shellcheck_disable_tail(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    let mut from = 0usize;
    while let Some(rel) = line[from..].find('#') {
        let pos = from + rel;
        from = pos + 1;
        let mut k = pos + 1;
        while k < bytes.len() && matches!(bytes[k], b' ' | b'\t') {
            k += 1;
        }
        let Some(after_sc) = strip_prefix_ci(&line[k..], "shellcheck") else {
            continue;
        };
        let ws_len = after_sc
            .bytes()
            .take_while(|b| matches!(b, b' ' | b'\t'))
            .count();
        if ws_len == 0 {
            continue;
        }
        if let Some(tail) = strip_prefix_ci(&after_sc[ws_len..], "disable") {
            if tail.is_empty()
                || tail.starts_with('=')
                || tail.starts_with(|c: char| c.is_ascii_whitespace())
            {
                return Some(tail);
            }
        }
    }
    None
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() < prefix.len() || !s.is_char_boundary(prefix.len()) {
        return None;
    }
    s[..prefix.len()]
        .eq_ignore_ascii_case(prefix)
        .then_some(&s[prefix.len()..])
}

/// Pre-AST raw UTF-8 scan of a single line for inline suppression directives.
/// Evaluates EVERY marker present on the line so a reasoned marker can never shadow
/// a violation marker on the same line.
pub(super) fn pre_ast_line_check(line: &str) -> Option<PreAstOutcome> {
    if line.contains("ast-grep-ignore") {
        return Some(PreAstOutcome::Violation(
            "law-g1.pre-ast-inline-ignore",
            REM_AST_GREP,
        ));
    }
    if line.contains("@ts-ignore") || line.contains("@ts-nocheck") {
        return Some(PreAstOutcome::Violation(
            "law-g1.pre-ast-inline-ignore",
            REM_IGNORE,
        ));
    }
    let mut saw_reasoned = false;
    if let Some(tail) = find_shellcheck_disable_tail(line) {
        if has_rule_id_and_why(tail) {
            saw_reasoned = true;
        } else {
            return Some(PreAstOutcome::Violation(
                "law-g1.pre-ast-inline-ignore",
                REM_IGNORE,
            ));
        }
    }
    for marker in [
        "#pragma warning disable",
        "@phpstan-ignore",
        "@psalm-suppress",
        "SuppressMessage",
        "@SuppressWarnings",
    ] {
        if let Some(pos) = line.find(marker) {
            let tail = &line[pos + marker.len()..];
            if has_rule_id_and_why(tail) {
                saw_reasoned = true;
            } else {
                return Some(PreAstOutcome::Violation(
                    "law-g1.pre-ast-inline-ignore",
                    REM_IGNORE,
                ));
            }
        }
    }
    if line.contains("NOLINTBEGIN") {
        return Some(PreAstOutcome::Violation(
            "law-g1.pre-ast-inline-ignore",
            REM_IGNORE,
        ));
    }
    for marker in ["NOLINTNEXTLINE", "NOLINT"] {
        let mut from = 0;
        while let Some(rel) = line[from..].find(marker) {
            let pos = from + rel;
            let after_idx = pos + marker.len();
            from = after_idx;
            if marker == "NOLINT"
                && (line[pos..].starts_with("NOLINTNEXTLINE")
                    || line[pos..].starts_with("NOLINTBEGIN"))
            {
                continue;
            }
            let tail = &line[after_idx..];
            if has_bracketed_rule_and_why(tail, '(', ')') {
                saw_reasoned = true;
            } else {
                return Some(PreAstOutcome::Violation(
                    "law-g1.pre-ast-inline-ignore",
                    REM_IGNORE,
                ));
            }
        }
    }
    let mut from = 0;
    while let Some(rel) = line[from..].find("eslint-disable") {
        let pos = from + rel;
        let rest = &line[pos..];
        if let Some(tail) = rest
            .strip_prefix("eslint-disable-next-line")
            .or_else(|| rest.strip_prefix("eslint-disable-line"))
        {
            from = pos + (rest.len() - tail.len());
            if has_rule_id_and_why(tail) {
                saw_reasoned = true;
            } else {
                return Some(PreAstOutcome::Violation(
                    "law-g1.pre-ast-inline-ignore",
                    REM_IGNORE,
                ));
            }
        } else {
            return Some(PreAstOutcome::Violation(
                "law-g1.pre-ast-inline-ignore",
                REM_IGNORE,
            ));
        }
    }
    saw_reasoned.then_some(PreAstOutcome::ReasonedAllow)
}
