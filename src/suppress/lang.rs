//! Language-specific marker detectors for the diff suppression guard.

use super::lex::{find_all, ident_at, is_ident, skip_blank, skip_ws, Family, Lexed, Syntax, Zone};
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

/// A Rust attribute's content: the text between `[` and its `]`, with comments and the insides
/// of string literals blanked, and the same text as written. `at` is the `#`.
fn rust_attr_body(lx: &Lexed<'_>, at: usize) -> Option<(String, String)> {
    let b = lx.text.as_bytes();
    let mut j = skip_blank(b, at + 1);
    if b.get(j) == Some(&b'!') {
        j = skip_blank(b, j + 1);
    }
    if b.get(j) != Some(&b'[') {
        return None;
    }
    let open = j + 1;
    let mut depth = 1usize;
    let mut k = open;
    while k < b.len() && k < open + 8192 {
        if lx.zone(k) == Zone::Code {
            match b[k] {
                b'[' | b'(' | b'{' => depth += 1,
                b']' | b')' | b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
        k += 1;
    }
    let end = k.min(b.len());
    let raw = lx.text.get(open..end)?.to_string();
    let code: String = raw
        .bytes()
        .enumerate()
        .map(|(i, c)| match lx.zone(open + i) {
            Zone::Code => c as char,
            _ if c == b'"' => '"',
            _ => ' ',
        })
        .collect();
    Some((code, raw))
}

/// `reason = "..."` with non-blank text inside the quotes.
fn has_reason(code: &str, raw: &str) -> bool {
    let b = code.as_bytes();
    find_all(code, 0, code.len(), "reason", false)
        .into_iter()
        .any(|at| {
            if at > 0 && is_ident(b[at - 1]) {
                return false;
            }
            let eq = skip_ws(b, at + 6);
            if b.get(eq) != Some(&b'=') {
                return false;
            }
            let open = skip_ws(b, eq + 1);
            if b.get(open) != Some(&b'"') {
                return false;
            }
            let close = code[open + 1..].find('"').map(|p| open + 1 + p);
            close.is_some_and(|close| {
                raw.get(open + 1..close)
                    .is_some_and(|inner| !inner.trim().is_empty())
            })
        })
}

/// What one attribute item is: `ignore`, `allow(...)`, `expect(...)`, or `cfg_attr(cond, items)`.
fn rust_attr_item(code: &str, raw: &str, out: &mut Vec<(Kind, bool)>) {
    let lead = code.len() - code.trim_start().len();
    let (code, raw) = (&code[lead..], raw.get(lead..).unwrap_or(""));
    let b = code.as_bytes();
    let name = ident_at(b, 0);
    let after = skip_ws(b, name.len());
    match name {
        b"ignore" if matches!(b.get(after), None | Some(b'=' | b'(')) => {
            out.push((Kind::TestSkip, false));
        }
        b"allow" | b"expect" if b.get(after) == Some(&b'(') => {
            out.push((Kind::LintAllow, has_reason(code, raw)));
        }
        b"cfg_attr" if b.get(after) == Some(&b'(') => {
            let inner_end = code.rfind(')').unwrap_or(code.len());
            let (mut depth, mut from, mut first) = (0usize, after + 1, true);
            let cut = |from: usize, to: usize, first: &mut bool, out: &mut Vec<(Kind, bool)>| {
                if !*first {
                    rust_attr_item(&code[from..to], raw.get(from..to).unwrap_or(""), out);
                }
                *first = false;
            };
            for (k, &byte) in b.iter().enumerate().take(inner_end).skip(after + 1) {
                match byte {
                    b'(' | b'[' | b'{' => depth += 1,
                    b')' | b']' | b'}' => depth = depth.saturating_sub(1),
                    b',' if depth == 0 => {
                        cut(from, k, &mut first, out);
                        from = k + 1;
                    }
                    _ => {}
                }
            }
            cut(from, inner_end.max(from), &mut first, out);
        }
        _ => {}
    }
}

fn rust_hits(lx: &Lexed<'_>, line: usize, out: &mut Vec<Hit>) {
    let (from, to) = lx.line_span(line);
    for at in find_all(lx.text, from, to, "#", false) {
        if lx.zone(at) != Zone::Code {
            continue;
        }
        let Some((code, raw)) = rust_attr_body(lx, at) else {
            continue;
        };
        let mut found = Vec::new();
        rust_attr_item(&code, &raw, &mut found);
        let mark: String = raw.split_whitespace().collect();
        for (kind, with_reason) in found {
            out.push(Hit {
                line,
                kind,
                with_reason,
                mark: mark.clone(),
            });
        }
    }
}

/// Test builders whose `.skip` marks a test skipped (Jest, Vitest, Mocha, Playwright, node:test).
const JS_TEST_ROOTS: [&str; 7] = [
    "it", "test", "describe", "suite", "context", "specify", "bench",
];
/// Jasmine and Jest spell a skipped test with an `x` in front.
const JS_X_NAMES: [&str; 5] = ["xit", "xdescribe", "xtest", "xspecify", "xcontext"];

fn js_hits(lx: &Lexed<'_>, line: usize, out: &mut Vec<Hit>) {
    let (from, to) = lx.line_span(line);
    let b = lx.text.as_bytes();
    let mut at = from;
    while at < to {
        let starts_name = (b[at].is_ascii_alphabetic() || b[at] == b'_' || b[at] == b'$')
            && lx.zone(at) == Zone::Code
            && (at == from || !(is_ident(b[at - 1]) || b[at - 1] == b'.' || b[at - 1] == b'$'));
        if !starts_name {
            at += 1;
            continue;
        }
        let mut segments: Vec<&str> = Vec::new();
        let mut end = at;
        loop {
            let seg = ident_at(b, end);
            if seg.is_empty() {
                break;
            }
            segments.push(std::str::from_utf8(seg).unwrap_or(""));
            end += seg.len();
            if b.get(end) == Some(&b'.') && end + 1 < to {
                end += 1;
            } else {
                break;
            }
        }
        let root = segments.first().copied().unwrap_or("");
        let skips = segments[1..].iter().any(|s| *s == "skip" || *s == "skipIf");
        let call = b.get(skip_blank(b, end)).copied();
        let hit = if JS_TEST_ROOTS.contains(&root) && skips {
            true
        } else if root == "this" && segments.len() == 2 && skips {
            call == Some(b'(')
        } else {
            JS_X_NAMES.contains(&root) && (segments.len() > 1 || call == Some(b'('))
        };
        if hit {
            let upto = segments
                .iter()
                .position(|s| *s == "skip" || *s == "skipIf")
                .map(|p| p + 1)
                .unwrap_or(1);
            out.push(Hit {
                line,
                kind: Kind::TestSkip,
                with_reason: false,
                mark: segments[..upto].join("."),
            });
        }
        at = end.max(at + 1);
    }
    for needle in ["@ts-ignore", "@ts-expect-error", "eslint-disable"] {
        comment_marker(lx, line, needle, false, out);
    }
}

fn comment_marker(lx: &Lexed<'_>, line: usize, needle: &str, any_case: bool, out: &mut Vec<Hit>) {
    let (from, to) = lx.line_span(line);
    for at in find_all(lx.text, from, to, needle, any_case) {
        if lx.zone(at) == Zone::Comment {
            out.push(Hit {
                line,
                kind: Kind::LintComment,
                with_reason: false,
                mark: lx.text[at..to].trim().to_string(),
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
    for at in find_all(lx.text, from, to, "noqa", true) {
        let bounded = !b.get(at + 4).is_some_and(|c| is_ident(*c))
            && lx.text[from..at].trim_end().ends_with('#');
        if lx.zone(at) == Zone::Comment && bounded {
            out.push(Hit {
                line,
                kind: Kind::LintComment,
                with_reason: false,
                mark: lx.text[at..to].trim().to_string(),
            });
            break;
        }
    }
    for at in find_all(lx.text, from, to, "type:", false) {
        let rest = lx.text[at + 5..to].trim_start();
        if lx.zone(at) == Zone::Comment && rest.starts_with("ignore") {
            out.push(Hit {
                line,
                kind: Kind::LintComment,
                with_reason: false,
                mark: lx.text[at..to].trim().to_string(),
            });
            break;
        }
    }
}

fn go_hits(lx: &Lexed<'_>, line: usize, out: &mut Vec<Hit>) {
    let (from, to) = lx.line_span(line);
    let b = lx.text.as_bytes();
    for needle in [".Skip(", ".Skipf(", ".SkipNow("] {
        for at in find_all(lx.text, from, to, needle, false) {
            let start = (from..at)
                .rev()
                .take_while(|i| is_ident(b[*i]))
                .last()
                .unwrap_or(at);
            let receiver = &lx.text[start..at];
            let bounded = start == from || b[start - 1] != b'.';
            if lx.zone(at) == Zone::Code && bounded && matches!(receiver, "t" | "b" | "tb" | "f") {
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
            && before.ends_with("//")
            && !b.get(at + 6).is_some_and(|c| is_ident(*c))
        {
            out.push(Hit {
                line,
                kind: Kind::LintComment,
                with_reason: false,
                mark: lx.text[at..to].trim().to_string(),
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
