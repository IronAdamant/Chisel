//! Language-specific marker detectors for the diff suppression guard.

use super::lex::{find_all, ident_at, is_ident, skip_trivia, skip_ws, Family, Lexed, Syntax, Zone};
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
/// of string literals blanked, the same text as written, and the byte offset past `]`.
/// `at` is the `#`.
pub(super) fn rust_attr_span(lx: &Lexed<'_>, at: usize) -> Option<(String, String, usize)> {
    let b = lx.text.as_bytes();
    let mut j = skip_trivia(lx, at + 1);
    if b.get(j) == Some(&b'!') {
        j = skip_trivia(lx, j + 1);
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
            // Preserve string delimiters only inside actual string literals (never inside comments).
            Zone::Str if c == b'"' => '"',
            _ => ' ',
        })
        .collect();
    Some((code, raw, (end + 1).min(b.len())))
}

/// `reason = "..."` with non-blank text inside the quotes.
fn has_reason(code: &str, raw: &str) -> bool {
    let b = code.as_bytes();
    let rb = raw.as_bytes();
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
            // Find the closing unescaped quote in the string literal.
            let mut p = open + 1;
            let mut close = None;
            while p < b.len() {
                if b[p] == b'"' {
                    let mut backslashes = 0usize;
                    let mut q = p;
                    while q > open + 1 && rb.get(q - 1) == Some(&b'\\') {
                        backslashes += 1;
                        q -= 1;
                    }
                    if backslashes.is_multiple_of(2) {
                        close = Some(p);
                        break;
                    }
                }
                p += 1;
            }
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
        let Some((code, raw, _)) = rust_attr_span(lx, at) else {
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

/// Bare Rust `#[allow(...)]` / `#[expect(...)]` attributes that start above `target_line`
/// (0-based) and span through `target_line` (e.g. after deleting `reason = "..."` from a
/// multiline attribute).
pub(super) fn rust_enclosing_bare_allows(lx: &Lexed<'_>, target_line: usize) -> Vec<Hit> {
    let mut out = Vec::new();
    let scan_from = target_line.saturating_sub(32);
    for line in scan_from..target_line {
        let (from, to) = lx.line_span(line);
        for at in find_all(lx.text, from, to, "#", false) {
            if lx.zone(at) != Zone::Code {
                continue;
            }
            let Some((code, raw, end_byte)) = rust_attr_span(lx, at) else {
                continue;
            };
            let end_line = lx.line_of_offset(end_byte.saturating_sub(1));
            if end_line + 1 < target_line {
                continue;
            }
            let mut found = Vec::new();
            rust_attr_item(&code, &raw, &mut found);
            let mark: String = raw.split_whitespace().collect();
            for (kind, with_reason) in found {
                if kind == Kind::LintAllow && !with_reason {
                    out.push(Hit {
                        line,
                        kind,
                        with_reason: false,
                        mark: mark.clone(),
                    });
                }
            }
        }
    }
    out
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
        let chain_limit = (at + 256).min(b.len());
        loop {
            let seg = ident_at(b, end);
            if seg.is_empty() {
                break;
            }
            segments.push(std::str::from_utf8(seg).unwrap_or(""));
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
        let root = segments.first().copied().unwrap_or("");
        let skips = segments[1..].iter().any(|s| *s == "skip" || *s == "skipIf");
        let after_chain = skip_trivia(lx, end);
        let call = (after_chain < chain_limit && lx.zone(after_chain) == Zone::Code)
            .then(|| b.get(after_chain).copied())
            .flatten();
        let hit = call == Some(b'(')
            && ((JS_TEST_ROOTS.contains(&root) && skips)
                || (root == "this" && segments.len() == 2 && skips)
                || JS_X_NAMES.contains(&root));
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
        at = (at + ident_at(b, at).len()).max(at + 1);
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
    // Python lint comments must sit at the start of a `#` directive, not inside prose.
    let mut emitted_noqa = false;
    let mut emitted_type_ignore = false;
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
