//! Language-specific marker detectors for the diff suppression guard.

use super::lex::{find_all, ident_at, is_ident, skip_trivia, Family, Lexed, Syntax, Zone};
use super::rust::rust_hits;
use super::Kind;

/// One marker found on a line, before the rules about what the diff adds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Hit {
    pub(super) line: usize,
    pub(super) kind: Kind,
    pub(super) with_reason: bool,
    /// The marker itself, to tell an edited marker from one left as it was.
    pub(super) mark: String,
}

/// Test builders whose `.skip` marks a test skipped (Jest, Vitest, Mocha, Playwright, node:test).
const JS_TEST_ROOTS: [&str; 7] = [
    "it", "test", "describe", "suite", "context", "specify", "bench",
];
/// Jasmine and Jest spell a skipped test with an `x` in front.
const JS_X_NAMES: [&str; 5] = ["xit", "xdescribe", "xtest", "xspecify", "xcontext"];

fn skip_trivia_back(lx: &Lexed<'_>, mut pos: usize) -> usize {
    let b = lx.text.as_bytes();
    while pos > 0 && (b[pos - 1].is_ascii_whitespace() || lx.zone(pos - 1) == Zone::Comment) {
        pos -= 1;
    }
    pos
}

/// Evaluate a JS/TS member chain starting at byte offset `start`, returning
/// `(hit_line, mark)` when it is a skipped test call.
fn js_chain_hit(lx: &Lexed<'_>, start: usize) -> Option<(usize, String)> {
    let b = lx.text.as_bytes();
    let mut segments: Vec<(&str, usize)> = Vec::new();
    let mut end = start;
    let chain_limit = (start + 256).min(b.len());
    loop {
        let seg = ident_at(b, end);
        if seg.is_empty() {
            break;
        }
        segments.push((
            std::str::from_utf8(seg).unwrap_or(""),
            lx.line_of_offset(end),
        ));
        end += seg.len();
        let after_seg = skip_trivia(lx, end);
        if after_seg < chain_limit
            && b.get(after_seg) == Some(&b'.')
            && lx.zone(after_seg) == Zone::Code
        {
            let next_seg = skip_trivia(lx, after_seg + 1);
            if next_seg < chain_limit && lx.zone(next_seg) == Zone::Code {
                end = next_seg;
                continue;
            }
        }
        break;
    }
    let root = segments.first().map(|(s, _)| *s).unwrap_or("");
    let skip_pos = segments[1..]
        .iter()
        .position(|(s, _)| matches!(*s, "skip" | "skipIf" | "only" | "fixme"))
        .map(|p| p + 1);
    let after_chain = skip_trivia(lx, end);
    let last_seg = segments.last().map(|(s, _)| *s).unwrap_or("");
    let is_call = after_chain < chain_limit
        && ((lx.zone(after_chain) == Zone::Code && b.get(after_chain) == Some(&b'('))
            || (last_seg == "each"
                && lx.zone(after_chain) == Zone::Str
                && b.get(after_chain) == Some(&b'`')));
    let hit = is_call
        && ((JS_TEST_ROOTS.contains(&root) && skip_pos.is_some())
            || (root == "this" && segments.len() == 2 && skip_pos.is_some())
            || JS_X_NAMES.contains(&root));
    if !hit {
        return None;
    }
    let upto = skip_pos.map(|p| p + 1).unwrap_or(1);
    let hit_line = skip_pos
        .map(|p| segments[p].1)
        .unwrap_or_else(|| segments[0].1);
    let mark = segments[..upto]
        .iter()
        .map(|(s, _)| *s)
        .collect::<Vec<_>>()
        .join(".");
    Some((hit_line, mark))
}

fn js_hits(lx: &Lexed<'_>, line: usize, out: &mut Vec<Hit>) {
    let (from, to) = lx.line_span(line);
    let b = lx.text.as_bytes();
    let mut at = from;
    while at < to {
        let starts_name = (b[at].is_ascii_alphabetic() || b[at] == b'_' || b[at] == b'$')
            && lx.zone(at) == Zone::Code
            && (at == from || !(is_ident(b[at - 1]) || b[at - 1] == b'.' || b[at - 1] == b'$'));
        if starts_name {
            if let Some((hit_line, mark)) = js_chain_hit(lx, at) {
                if hit_line == line {
                    out.push(Hit {
                        line,
                        kind: Kind::TestSkip,
                        with_reason: false,
                        mark,
                    });
                }
            }
            at = (at + ident_at(b, at).len()).max(at + 1);
            continue;
        }
        // Continuation line starting a `.skip` / `.skipIf` chain under a root on an earlier line.
        if b[at] == b'.' && lx.zone(at) == Zone::Code {
            let prev_end = skip_trivia_back(lx, at);
            if prev_end > 0 && lx.line_of_offset(prev_end - 1) < line {
                let mut root_start = prev_end;
                let floor = at.saturating_sub(256);
                while root_start > floor {
                    let mut p = root_start;
                    while p > floor && is_ident(b[p - 1]) {
                        p -= 1;
                    }
                    if p == root_start {
                        break;
                    }
                    root_start = p;
                    let before = skip_trivia_back(lx, root_start);
                    if before > floor && b[before - 1] == b'.' && lx.zone(before - 1) == Zone::Code
                    {
                        root_start = skip_trivia_back(lx, before - 1);
                    } else {
                        break;
                    }
                }
                if root_start < prev_end && lx.zone(root_start) == Zone::Code {
                    if let Some((hit_line, mark)) = js_chain_hit(lx, root_start) {
                        if hit_line == line {
                            out.push(Hit {
                                line,
                                kind: Kind::TestSkip,
                                with_reason: false,
                                mark,
                            });
                        }
                    }
                }
            }
        }
        at += 1;
    }
    for needle in [
        "@ts-ignore",
        "@ts-expect-error",
        "@ts-nocheck",
        "eslint-disable",
    ] {
        comment_marker(lx, line, needle, false, out);
    }
}

fn comment_span_end(lx: &Lexed<'_>, start: usize, line_to: usize) -> usize {
    let mut end = start;
    while end < line_to && lx.zone(end) == Zone::Comment {
        end += 1;
    }
    let slice = &lx.text[start..end];
    slice.find("*/").map(|p| start + p).unwrap_or(end)
}

fn comment_marker(lx: &Lexed<'_>, line: usize, needle: &str, any_case: bool, out: &mut Vec<Hit>) {
    let (from, to) = lx.line_span(line);
    for at in find_all(lx.text, from, to, needle, any_case) {
        if lx.zone(at) == Zone::Comment {
            let end = comment_span_end(lx, at, to);
            out.push(Hit {
                line,
                kind: Kind::LintComment,
                with_reason: false,
                mark: lx.text[at..end].trim().to_string(),
            });
            return;
        }
    }
}

fn code_word(lx: &Lexed<'_>, at: usize, allow_dot_before: bool) -> bool {
    let b = lx.text.as_bytes();
    lx.zone(at) == Zone::Code
        && (at == 0 || !(is_ident(b[at - 1]) || (!allow_dot_before && b[at - 1] == b'.')))
}

fn python_hits(lx: &Lexed<'_>, line: usize, out: &mut Vec<Hit>) {
    let (from, to) = lx.line_span(line);
    let b = lx.text.as_bytes();
    let mut skip = |mark: &str| {
        out.push(Hit {
            line,
            kind: Kind::TestSkip,
            with_reason: false,
            mark: mark.to_string(),
        })
    };
    for at in find_all(lx.text, from, to, "mark.skip", false) {
        let rest = &b[at + 9..to];
        let tail = if rest.starts_with(b"if") { 2 } else { 0 };
        if code_word(lx, at, true) && !rest.get(tail).is_some_and(|c| is_ident(*c)) {
            skip(if tail == 2 {
                "mark.skipif"
            } else {
                "mark.skip"
            });
        }
    }
    for needle in ["pytest.skip(", "unittest.skip", ".skipTest(", "SkipTest("] {
        for at in find_all(lx.text, from, to, needle, false) {
            let ok = match needle {
                "unittest.skip" => {
                    let rest = &b[at + needle.len()..to];
                    let tail = if rest.starts_with(b"If") {
                        2
                    } else if rest.starts_with(b"Unless") {
                        6
                    } else {
                        0
                    };
                    code_word(lx, at, false) && !rest.get(tail).is_some_and(|c| is_ident(*c))
                }
                ".skipTest(" => lx.zone(at) == Zone::Code,
                _ => code_word(lx, at, true),
            };
            if ok {
                skip(needle.trim_end_matches('('));
            }
        }
    }
    let text = lx.line(line).trim_start();
    for name in ["@skipIf", "@skipUnless", "@skip"] {
        if let Some(rest) = text.strip_prefix(name) {
            let lead = from + (lx.line(line).len() - text.len());
            if lx.zone(lead) == Zone::Code && !rest.bytes().next().is_some_and(is_ident) {
                skip(name);
            }
            break;
        }
    }
    // Python lint comments must sit at the start of a `#` directive, not inside prose.
    let mut emitted_noqa = false;
    let mut emitted_type_ignore = false;
    let mut emitted_other_lint = false;
    for at in find_all(lx.text, from, to, "#", false) {
        if lx.zone(at) != Zone::Comment {
            continue;
        }
        let body = lx.text[at + 1..to].trim_start();
        let lower = body.to_ascii_lowercase();
        let noqa_tail = lower
            .strip_prefix("ruff:")
            .or_else(|| lower.strip_prefix("flake8:"))
            .map(str::trim_start)
            .unwrap_or(lower.as_str());
        if !emitted_noqa
            && noqa_tail
                .strip_prefix("noqa")
                .is_some_and(|r| !r.bytes().next().is_some_and(is_ident))
        {
            out.push(Hit {
                line,
                kind: Kind::LintComment,
                with_reason: false,
                mark: body.trim_end().to_string(),
            });
            emitted_noqa = true;
        }
        if !emitted_type_ignore
            && body
                .strip_prefix("type:")
                .map(str::trim_start)
                .and_then(|r| r.strip_prefix("ignore"))
                .is_some_and(|r| !r.bytes().next().is_some_and(is_ident))
        {
            out.push(Hit {
                line,
                kind: Kind::LintComment,
                with_reason: false,
                mark: body.trim_end().to_string(),
            });
            emitted_type_ignore = true;
        }
        let is_extra_py_lint = lower
            .strip_prefix("mypy:")
            .map(str::trim_start)
            .is_some_and(|r| r.starts_with("ignore-errors") || r.starts_with("disable-error-code"))
            || lower
                .strip_prefix("pylint:")
                .map(str::trim_start)
                .is_some_and(|r| r.starts_with("disable"))
            || lower
                .strip_prefix("pyright:")
                .map(str::trim_start)
                .and_then(|r| r.strip_prefix("ignore"))
                .is_some_and(|r| !r.bytes().next().is_some_and(is_ident))
            || lower
                .strip_prefix("nosec")
                .is_some_and(|r| !r.bytes().next().is_some_and(is_ident));
        if !emitted_other_lint && is_extra_py_lint {
            out.push(Hit {
                line,
                kind: Kind::LintComment,
                with_reason: false,
                mark: body.trim_end().to_string(),
            });
            emitted_other_lint = true;
        }
    }
}

/// Extract Go test parameter names declared with `*testing.T`, `*testing.B`, `*testing.F`,
/// or `testing.TB` (e.g. `func TestX(tt *testing.T)` -> `"tt"`).
fn go_testing_param_names(text: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let b = text.as_bytes();
    for marker in ["*testing.T", "*testing.B", "*testing.F", "testing.TB"] {
        for pos in find_all(text, 0, b.len(), marker, false) {
            let after = pos + marker.len();
            if b.get(after).is_some_and(|c| is_ident(*c)) {
                continue;
            }
            let mut end = pos;
            while end > 0 && b[end - 1].is_ascii_whitespace() {
                end -= 1;
            }
            let mut start = end;
            while start > 0 && is_ident(b[start - 1]) {
                start -= 1;
            }
            if start < end {
                let param = &text[start..end];
                if !names.contains(&param) {
                    names.push(param);
                }
            }
        }
    }
    names
}

fn go_hits(lx: &Lexed<'_>, line: usize, out: &mut Vec<Hit>) {
    let (from, to) = lx.line_span(line);
    let b = lx.text.as_bytes();
    let line_str = &lx.text[from..to];
    let testing_params = if line_str.contains(".Skip") && lx.text.contains("testing.") {
        go_testing_param_names(lx.text)
    } else {
        Vec::new()
    };
    for needle in [".Skip(", ".Skipf(", ".SkipNow("] {
        for at in find_all(lx.text, from, to, needle, false) {
            let start = (from..at)
                .rev()
                .take_while(|i| is_ident(b[*i]))
                .last()
                .unwrap_or(at);
            let receiver = &lx.text[start..at];
            let bounded = start == from || b[start - 1] != b'.';
            let is_test_recv = matches!(receiver, "t" | "b" | "tb" | "f" | "tt")
                || testing_params.contains(&receiver)
                || (!receiver.is_empty() && matches!(needle, ".Skipf(" | ".SkipNow("));
            if lx.zone(at) == Zone::Code && bounded && is_test_recv {
                out.push(Hit {
                    line,
                    kind: Kind::TestSkip,
                    with_reason: false,
                    mark: format!("{receiver}{}", needle.trim_end_matches('(')),
                });
            }
        }
    }
    for at in find_all(lx.text, from, to, "nolint", false) {
        let before = lx.text[from..at].trim_end();
        if lx.zone(at) == Zone::Comment
            && (before.ends_with("//") || before.ends_with("/*"))
            && !b.get(at + 6).is_some_and(|c| is_ident(*c))
        {
            let end = comment_span_end(lx, at, to);
            out.push(Hit {
                line,
                kind: Kind::LintComment,
                with_reason: false,
                mark: lx.text[at..end].trim().to_string(),
            });
            break;
        }
    }
}

fn jvm_hits(lx: &Lexed<'_>, line: usize, out: &mut Vec<Hit>) {
    let (from, to) = lx.line_span(line);
    let b = lx.text.as_bytes();
    for needle in ["@Disabled", "@Ignore"] {
        for at in find_all(lx.text, from, to, needle, false) {
            if lx.zone(at) == Zone::Code && !b.get(at + needle.len()).is_some_and(|c| is_ident(*c))
            {
                out.push(Hit {
                    line,
                    kind: Kind::TestSkip,
                    with_reason: false,
                    mark: needle.to_string(),
                });
            }
        }
    }
}

fn script_hits(lx: &Lexed<'_>, line: usize, out: &mut Vec<Hit>) {
    let (from, to) = lx.line_span(line);
    let b = lx.text.as_bytes();
    for at in find_all(lx.text, from, to, "--no-verify", false) {
        let before_ok = at == from || !(is_ident(b[at - 1]) || b[at - 1] == b'-');
        let after_ok = !b.get(at + 11).is_some_and(|c| is_ident(*c) || *c == b'-');
        if lx.zone(at) != Zone::Comment && before_ok && after_ok {
            out.push(Hit {
                line,
                kind: Kind::HookBypass,
                with_reason: false,
                mark: "--no-verify".into(),
            });
            break;
        }
    }
}

/// Every marker on `line` of a file of this kind.
pub(super) fn line_hits(lx: &Lexed<'_>, line: usize, syntax: Syntax, family: Family) -> Vec<Hit> {
    let mut out = Vec::new();
    match family {
        Family::Prose => return out,
        Family::Rust => rust_hits(lx, line, &mut out),
        Family::Js => js_hits(lx, line, &mut out),
        Family::Python => python_hits(lx, line, &mut out),
        Family::Go => go_hits(lx, line, &mut out),
        Family::Jvm => jvm_hits(lx, line, &mut out),
        Family::C => comment_marker(lx, line, "NOLINT", false, &mut out),
        Family::Script => script_hits(lx, line, &mut out),
        Family::Other => {}
    }
    let (from, to) = lx.line_span(line);
    for at in find_all(lx.text, from, to, "gitleaks:allow", true) {
        if syntax == Syntax::Plain || lx.zone(at) == Zone::Comment {
            out.push(Hit {
                line,
                kind: Kind::SecretScanAllow,
                with_reason: false,
                mark: "gitleaks:allow".into(),
            });
            break;
        }
    }
    out
}
