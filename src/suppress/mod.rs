//! What a diff adds that switches a check off. `diff_impact` reports it in two lists:
//! `suppressions` (a test skip, a lint allow without a reason, a lint-silencing comment, a hook
//! bypass, a secret-scan allow) and `allows_with_reason` (Rust `#[allow(...)]` / `#[expect(...)]`
//! that carry `reason = "..."`: listed, never a fault).
//!
//! A gate may stop work on the first list, so three rules keep it right:
//! 1. A marker counts only where it acts: an attribute, decorator or call in code, a lint comment
//!    in a comment, in a language that has it. The same characters inside a string literal (a
//!    test fixture, a table of patterns) or in a document are text.
//! 2. `.skip(` counts only on a test builder (`it.skip`, `describe.skip`, `test.skip`). An
//!    iterator's `.skip(`, `skip_while`, `step_by` and the like never count, in any language.
//! 3. Only what the diff adds counts. A marker the same hunk also removes (an edit on a line that
//!    already carried it, a re-indented block) and a marker that moved together with the line
//!    after it are not additions.

pub mod corpus;
mod corpus_rules;
mod lang;
mod lex;
mod rust;
mod rust_macro;

use crate::json::Value;
use lang::{line_hits, Hit};
use lex::{classify, Family, Lexed, Syntax};
use rust::rust_enclosing_hits;
pub(crate) use rust_macro::rust_enclosing_mod_lines as enclosing_rust_mod_lines;
use std::collections::BTreeMap;

/// Maximum `allows_with_reason` entries returned inline (`allows_with_reason_total` reports more).
pub const MAX_ALLOWS_WITH_REASON: usize = 20;

/// What a finding switches off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A test marked skipped or ignored.
    TestSkip,
    /// A Rust `#[allow(...)]` or `#[expect(...)]`.
    LintAllow,
    /// A comment that silences a linter or type checker for a line or a file.
    LintComment,
    /// `--no-verify` in a script or CI file.
    HookBypass,
    /// `gitleaks:allow`.
    SecretScanAllow,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TestSkip => "test_skip",
            Self::LintAllow => "lint_allow",
            Self::LintComment => "lint_comment",
            Self::HookBypass => "hook_bypass",
            Self::SecretScanAllow => "secret_scan_allow",
        }
    }
}

/// One marker the diff adds: where, what kind, and the line as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub file: String,
    pub line: usize,
    pub kind: Kind,
    pub text: String,
}

impl Finding {
    pub fn to_value(&self) -> Value {
        Value::object(vec![
            ("file".into(), Value::String(self.file.clone())),
            ("line".into(), Value::Int(self.line as i64)),
            ("kind".into(), Value::String(self.kind.as_str().into())),
            ("text".into(), Value::String(self.text.clone())),
        ])
    }
}

/// The two lists of one diff.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Scan {
    pub suppressions: Vec<Finding>,
    pub allows_with_reason: Vec<Finding>,
}

/// One hunk of a file's diff: the lines it removes and the lines it adds, each with its
/// 1-based line number (in the old file, in the new file).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Hunk {
    pub new_start: usize,
    /// 1-based line in the new file immediately preceding deleted lines (`0` if before line 1).
    pub del_after: Option<usize>,
    pub removed: Vec<(usize, String)>,
    pub added: Vec<(usize, String)>,
}

/// The hunks of one file's unified diff section.
pub fn hunks_of_section(section: &str) -> Vec<Hunk> {
    let mut out: Vec<Hunk> = Vec::new();
    let (mut old_line, mut new_line, mut new_count) = (0usize, 0usize, 1usize);
    let parse_num = |s: &str| -> Option<usize> {
        let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
        digits.parse().ok()
    };
    let parse_range = |part: &str| -> (usize, usize) {
        let mut it = part.splitn(2, ',');
        let start = it.next().and_then(parse_num).unwrap_or(1);
        let count = it.next().and_then(parse_num).unwrap_or(1);
        (start, count)
    };
    for line in section.lines() {
        if let Some(rest) = line.strip_prefix("@@ ") {
            let mut parts = rest.split(' ');
            old_line = parts
                .next()
                .and_then(|p| p.strip_prefix('-'))
                .map(|p| parse_range(p).0)
                .unwrap_or(1);
            let (ns, nc) = parts
                .next()
                .and_then(|p| p.strip_prefix('+'))
                .map(parse_range)
                .unwrap_or((1, 1));
            new_line = ns;
            new_count = nc;
            out.push(Hunk {
                new_start: ns,
                del_after: None,
                removed: Vec::new(),
                added: Vec::new(),
            });
            continue;
        }
        if line.starts_with("+++ ") || line.starts_with("--- ") || line.starts_with("diff --git ") {
            continue;
        }
        let Some(hunk) = out.last_mut() else {
            continue;
        };
        if let Some(added) = line.strip_prefix('+') {
            hunk.added.push((new_line.max(1), added.to_string()));
            new_line = new_line.max(1) + 1;
        } else if let Some(removed) = line.strip_prefix('-') {
            if hunk.del_after.is_none() {
                hunk.del_after = Some(if new_count == 0 {
                    new_line
                } else {
                    new_line.saturating_sub(1)
                });
            }
            hunk.removed.push((old_line.max(1), removed.to_string()));
            old_line = old_line.max(1) + 1;
        } else if line.starts_with(' ') {
            old_line += 1;
            new_line += 1;
        }
    }
    out
}

/// The lines a section adds, with their line numbers in the new file.
pub fn added_lines_from_section(section: &str) -> Vec<(usize, String)> {
    hunks_of_section(section)
        .into_iter()
        .flat_map(|h| h.added)
        .collect()
}

fn one_line(raw: &str, max_chars: usize) -> String {
    let flat: String = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max_chars)
        .collect();
    crate::sanitize::sanitize_untrusted_text(&flat)
}

/// Markers of numbered lines outside a whole-file view: consecutive runs are lexed together.
fn hits_of_runs(lines: &[(usize, String)], syntax: Syntax, family: Family) -> Vec<(usize, Hit)> {
    let mut out = Vec::new();
    let mut from = 0;
    while from < lines.len() {
        let mut to = from + 1;
        while to < lines.len() && lines[to].0 == lines[to - 1].0 + 1 {
            to += 1;
        }
        let text = lines[from..to]
            .iter()
            .map(|(_, t)| t.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let lx = Lexed::new(&text, syntax);
        for i in 0..lx.line_count() {
            for hit in line_hits(&lx, i, syntax, family) {
                out.push((from + i, hit));
            }
        }
        from = to;
    }
    out
}

/// The line a marker applies to: the next non-blank line of the same run that is not another
/// attribute or decorator. A marker that moved with it is the same marker.
fn anchor(lines: &[(usize, String)], at: usize) -> Option<&str> {
    let mut k = at + 1;
    while k < lines.len() && lines[k].0 == lines[k - 1].0 + 1 {
        let text = lines[k].1.trim();
        if !(text.is_empty()
            || text.starts_with("#[")
            || text.starts_with("#![")
            || text.starts_with('@'))
        {
            return Some(text);
        }
        k += 1;
    }
    None
}

/// What the diff adds. `sections` are the per-file unified diffs, `untracked` the new files
/// with their content, and `read_new` returns a changed file as it is now (its comments and
/// strings are told apart from the whole file; without it, from the changed lines alone).
pub fn scan_diff(
    sections: &BTreeMap<String, String>,
    untracked: &[(String, String)],
    read_new: &dyn Fn(&str) -> Option<String>,
) -> Scan {
    let mut added: Vec<(String, usize, String, Hit, Option<String>)> = Vec::new();
    let mut gone: Vec<(Kind, String, String)> = Vec::new();
    for (file, section) in sections {
        let (syntax, family) = classify(file);
        if family == Family::Prose {
            continue;
        }
        let hunks = hunks_of_section(section);
        let wanted = hunks.iter().any(|h| {
            h.added.iter().chain(&h.removed).any(|(_, t)| {
                could_mark(t)
                    || (family == Family::Rust
                        && (t.contains('"')
                            || t.contains("reason")
                            || t.contains("ignore")
                            || t.contains("allow")
                            || t.contains("expect")
                            || t.contains("cfg")
                            || t.contains("any(")
                            || t.contains("false")))
            })
        });
        if !wanted {
            continue;
        }
        let whole = read_new(file).filter(|text| {
            let lines: Vec<&str> = text.lines().collect();
            hunks.iter().flat_map(|h| &h.added).all(|(n, t)| {
                lines
                    .get(n.wrapping_sub(1))
                    .is_some_and(|l| l.trim_end_matches('\r') == t.trim_end_matches('\r'))
            })
        });
        let lexed = whole.as_deref().map(|text| Lexed::new(text, syntax));
        for hunk in &hunks {
            let new_hits: Vec<(usize, Hit)> = match &lexed {
                Some(lx) => hunk
                    .added
                    .iter()
                    .enumerate()
                    .flat_map(|(i, (n, _))| {
                        line_hits(lx, n - 1, syntax, family)
                            .into_iter()
                            .map(move |h| (i, h))
                    })
                    .collect(),
                None => hits_of_runs(&hunk.added, syntax, family),
            };
            let mut old_hits = hits_of_runs(&hunk.removed, syntax, family);
            for (i, hit) in new_hits {
                if let Some(p) = old_hits
                    .iter()
                    .position(|(_, o)| o.kind == hit.kind && o.mark == hit.mark)
                {
                    old_hits.remove(p);
                    continue;
                }
                let (line_no, text) = &hunk.added[i];
                let applies_to = anchor(&hunk.added, i).map(str::to_string);
                added.push((file.clone(), *line_no, text.clone(), hit, applies_to));
            }
            for (i, hit) in old_hits {
                if let Some(applies_to) = anchor(&hunk.removed, i) {
                    gone.push((
                        hit.kind,
                        hunk.removed[i].1.trim().to_string(),
                        applies_to.to_string(),
                    ));
                }
            }
            // If a hunk modified or removed lines inside an existing multiline Rust attribute
            // (e.g. removing/blanking a `reason` string or changing `inline` to `ignore`/`allow`
            // inside `#[cfg_attr(...)]`), re-evaluate that enclosing attribute in the new file.
            if family == Family::Rust {
                if let Some(lx) = &lexed {
                    let reason_touched = hunk
                        .removed
                        .iter()
                        .any(|(_, t)| t.contains("reason") || t.contains('"'));
                    let attr_kw_added = hunk.added.iter().any(|(_, t)| {
                        t.contains("ignore")
                            || t.contains("allow")
                            || t.contains("expect")
                            || t.contains("cfg")
                            || t.contains("any(")
                            || t.contains("false")
                    });
                    if reason_touched || attr_kw_added {
                        let span = if let (Some((first, _)), Some((last, _))) =
                            (hunk.added.first(), hunk.added.last())
                        {
                            Some((first.saturating_sub(1), last.saturating_sub(1), false))
                        } else if let Some(del_after) = hunk.del_after.filter(|&n| n > 0) {
                            let boundary = del_after - 1;
                            Some((boundary, boundary, true))
                        } else {
                            None
                        };
                        if let Some((range_start, range_end, strict_boundary)) = span {
                            for hit in
                                rust_enclosing_hits(lx, range_start, range_end, strict_boundary)
                            {
                                let attr_line_no = hit.line + 1;
                                if hunk.added.iter().any(|(n, _)| *n == attr_line_no) {
                                    continue;
                                }
                                let relevant = (hit.kind == Kind::TestSkip && attr_kw_added)
                                    || (hit.kind == Kind::LintAllow
                                        && (reason_touched || attr_kw_added));
                                if relevant {
                                    let attr_text = lx.line(hit.line).to_string();
                                    added.push((file.clone(), attr_line_no, attr_text, hit, None));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    for (file, content) in untracked {
        let (syntax, family) = classify(file);
        if family == Family::Prose
            || (family == Family::Other
                && syntax == Syntax::Plain
                && content.as_bytes().contains(&0))
            || !could_mark(content)
        {
            continue;
        }
        let lx = Lexed::new(content, syntax);
        for line in 0..lx.line_count() {
            for hit in line_hits(&lx, line, syntax, family) {
                added.push((file.clone(), line + 1, lx.line(line).to_string(), hit, None));
            }
        }
    }
    let mut scan = Scan::default();
    for (file, line, text, hit, applies_to) in added {
        if let Some(applies_to) = &applies_to {
            if let Some(p) = gone
                .iter()
                .position(|(k, t, a)| *k == hit.kind && t == text.trim() && a == applies_to)
            {
                gone.remove(p);
                continue;
            }
        }
        let list = if hit.kind == Kind::LintAllow && hit.with_reason {
            &mut scan.allows_with_reason
        } else {
            &mut scan.suppressions
        };
        if list
            .last()
            .is_some_and(|f: &Finding| f.file == file && f.line == line && f.kind == hit.kind)
        {
            continue;
        }
        list.push(Finding {
            file,
            line,
            kind: hit.kind,
            text: one_line(&text, 160),
        });
    }
    scan
}

/// A cheap test before a file is read and lexed: could this text hold any marker at all?
fn could_mark(text: &str) -> bool {
    const HINTS: [&str; 18] = [
        "#",
        "skip",
        "Skip",
        ".only",
        ".fixme",
        "xit",
        "xdescribe",
        "xtest",
        "xspecify",
        "xcontext",
        "@ts-",
        "eslint-disable",
        "nolint",
        "NOLINT",
        "@Disabled",
        "@Ignore",
        "--no-verify",
        "gitleaks",
    ];
    HINTS.iter().any(|h| text.contains(h)) || text.to_ascii_lowercase().contains("gitleaks:allow")
}
