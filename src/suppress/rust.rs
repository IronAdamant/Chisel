//! Rust attribute suppression detector (`#[ignore]`, `#[allow]`, `#[expect]`, `#[cfg_attr]`).

use super::lang::Hit;
use super::lex::{find_all, ident_at, is_ident, skip_trivia, skip_ws, Lexed, Zone};
use super::rust_macro::rust_macro_attr_hits;
use super::Kind;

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
    // Preserve only the outer opening and closing `"` of each `Zone::Str` token (never quotes
    // inside comments or escaped/embedded quotes inside normal or raw string literals).
    let mut code = vec![b' '; raw.len()];
    let mut i = 0;
    while i < raw.len() {
        match lx.zone(open + i) {
            Zone::Code => {
                code[i] = raw.as_bytes()[i];
                i += 1;
            }
            Zone::Str => {
                let start = i;
                while i < raw.len() && lx.zone(open + i) == Zone::Str {
                    i += 1;
                }
                let slice = &raw.as_bytes()[start..i];
                if let Some(first_q) = slice.iter().position(|c| *c == b'"') {
                    code[start + first_q] = b'"';
                    if let Some(last_q) = slice.iter().rposition(|c| *c == b'"') {
                        if last_q > first_q {
                            code[start + last_q] = b'"';
                        }
                    }
                }
            }
            Zone::Comment => i += 1,
        }
    }
    let code = String::from_utf8(code).unwrap_or_default();
    Some((code, raw, (end + 1).min(b.len())))
}

/// `reason = "..."` (normal or raw string) with non-blank text inside the quotes.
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

/// Read an attribute identifier at the start of `b`, stripping Rust's `r#` raw-ident prefix
/// (and optional `core::`/`std::` prelude paths) so `#[r#ignore]`, `#[r#allow]`, and
/// `#[r#cfg_attr]` are normalized identically to plain identifiers.
fn rust_attr_ident(b: &[u8]) -> (&[u8], usize) {
    let mut pos = 0usize;
    let mut last_name: &[u8] = b"";
    loop {
        let p = skip_ws(b, pos);
        let raw_start = if b.get(p..p + 2) == Some(b"r#") {
            p + 2
        } else {
            p
        };
        let name = ident_at(b, raw_start);
        if name.is_empty() {
            return (last_name, pos);
        }
        last_name = name;
        pos = raw_start + name.len();
        let after = skip_ws(b, pos);
        if b.get(after..after + 2) == Some(b"::") {
            pos = after + 2;
            continue;
        }
        return (last_name, pos);
    }
}

/// Split top-level comma-separated arguments inside a balanced `(...)` slice.
fn split_top_level_args(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0usize, 0usize);
    for (idx, byte) in s.bytes().enumerate() {
        match byte {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                let part = s[start..idx].trim();
                if !part.is_empty() {
                    out.push(part);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = s[start..].trim();
    if !tail.is_empty() {
        out.push(tail);
    }
    out
}

/// Evaluate compile-time-constant `#[cfg(...)]` predicates (`false`, `true`, `any()`,
/// `all()`, `not(...)`). Returns `Some(false)` for unconditionally disabled predicates
/// (`#[cfg(any())]`, `#[cfg(false)]`, `#[cfg(not(all()))]`, `#[cfg(not(true))]`, or
/// nesting deeper than 16 which fails closed).
fn eval_cfg_const(expr: &str, depth: usize) -> Option<bool> {
    if depth > 16 {
        return Some(false);
    }
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return None;
    }
    let b = trimmed.as_bytes();
    let (name, after_name) = rust_attr_ident(b);
    let rest = trimmed[after_name..].trim();
    match name {
        b"false" if rest.is_empty() => Some(false),
        b"true" if rest.is_empty() => Some(true),
        b"any" | b"all" | b"not" if rest.starts_with('(') && rest.ends_with(')') => {
            let inner = &rest[1..rest.len() - 1];
            let args = split_top_level_args(inner);
            match name {
                b"any" => {
                    if args.is_empty() {
                        return Some(false);
                    }
                    let mut all_false = true;
                    for a in args {
                        match eval_cfg_const(a, depth + 1) {
                            Some(true) => return Some(true),
                            Some(false) => {}
                            None => all_false = false,
                        }
                    }
                    all_false.then_some(false)
                }
                b"all" => {
                    if args.is_empty() {
                        return Some(true);
                    }
                    let mut all_true = true;
                    for a in args {
                        match eval_cfg_const(a, depth + 1) {
                            Some(false) => return Some(false),
                            Some(true) => {}
                            None => all_true = false,
                        }
                    }
                    all_true.then_some(true)
                }
                b"not" if args.len() == 1 => eval_cfg_const(args[0], depth + 1).map(|v| !v),
                _ => None,
            }
        }
        _ => None,
    }
}

/// What one attribute item is: `ignore`, `allow(...)`, `expect(...)`, `cfg(<always-false>)`,
/// or `cfg_attr(cond, items)` (all tolerating `r#` raw identifiers).
pub(super) fn rust_attr_item(code: &str, raw: &str, out: &mut Vec<(Kind, bool)>) {
    let lead = code.len() - code.trim_start().len();
    let (code, raw) = (&code[lead..], raw.get(lead..).unwrap_or(""));
    let b = code.as_bytes();
    let (name, after_ident) = rust_attr_ident(b);
    let after = skip_ws(b, after_ident);
    match name {
        b"ignore" if matches!(b.get(after), None | Some(b'=' | b'(')) => {
            out.push((Kind::TestSkip, false));
        }
        b"allow" | b"expect" if b.get(after) == Some(&b'(') => {
            out.push((Kind::LintAllow, has_reason(code, raw)));
        }
        b"cfg" if b.get(after) == Some(&b'(') => {
            let inner_end = code.rfind(')').unwrap_or(code.len());
            if inner_end > after + 1
                && eval_cfg_const(&code[after + 1..inner_end], 0) == Some(false)
            {
                out.push((Kind::TestSkip, false));
            }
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

/// Blank comments and string-literal interiors inside `open..end`, keeping outer `"` quotes
/// so `has_reason` still sees string boundaries accurately.
pub(super) fn code_view_span(lx: &Lexed<'_>, open: usize, end: usize) -> Option<(String, String)> {
    let raw = lx.text.get(open..end)?.to_string();
    let mut code = vec![b' '; raw.len()];
    let mut i = 0;
    while i < raw.len() {
        match lx.zone(open + i) {
            Zone::Code => {
                code[i] = raw.as_bytes()[i];
                i += 1;
            }
            Zone::Str => {
                let start = i;
                while i < raw.len() && lx.zone(open + i) == Zone::Str {
                    i += 1;
                }
                let slice = &raw.as_bytes()[start..i];
                if let Some(first_q) = slice.iter().position(|c| *c == b'"') {
                    code[start + first_q] = b'"';
                    if let Some(last_q) = slice.iter().rposition(|c| *c == b'"') {
                        if last_q > first_q {
                            code[start + last_q] = b'"';
                        }
                    }
                }
            }
            Zone::Comment => i += 1,
        }
    }
    Some((String::from_utf8(code).unwrap_or_default(), raw))
}

pub(super) fn rust_hits(lx: &Lexed<'_>, line: usize, out: &mut Vec<Hit>) {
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
    rust_macro_attr_hits(lx, line, out);
}

/// Rust attributes (`TestSkip` or bare `LintAllow`) whose `[...]` span overlaps the changed
/// lines in the new file.
///
/// For added/modified lines (`strict_boundary == false`), `line..=end_line` must overlap
/// `range_start..=range_end` (0-based). For a pure deletion strictly between 0-based
/// `range_start` and `range_start + 1` (`strict_boundary == true`), the attribute must strictly
/// span across that deletion boundary (`line <= range_start && end_line > range_start`).
pub(super) fn rust_enclosing_hits(
    lx: &Lexed<'_>,
    range_start: usize,
    range_end: usize,
    strict_boundary: bool,
) -> Vec<Hit> {
    let mut out = Vec::new();
    let Some(last_line) = lx.line_count().checked_sub(1) else {
        return out;
    };
    if range_start > last_line {
        return out;
    }
    let scan_to = range_end.min(last_line);
    let scan_from = range_start.saturating_sub(32);
    for line in scan_from..=scan_to {
        let (from, to) = lx.line_span(line);
        for at in find_all(lx.text, from, to, "#", false) {
            if lx.zone(at) != Zone::Code {
                continue;
            }
            let Some((code, raw, end_byte)) = rust_attr_span(lx, at) else {
                continue;
            };
            let end_line = lx.line_of_offset(end_byte.saturating_sub(1));
            let overlaps = if strict_boundary {
                line <= range_start && end_line > range_start
            } else {
                line <= range_end && end_line >= range_start
            };
            if !overlaps {
                continue;
            }
            let mut found = Vec::new();
            rust_attr_item(&code, &raw, &mut found);
            let mark: String = raw.split_whitespace().collect();
            for (kind, with_reason) in found {
                if kind == Kind::TestSkip || (kind == Kind::LintAllow && !with_reason) {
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
