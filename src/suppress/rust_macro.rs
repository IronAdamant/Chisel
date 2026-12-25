//! Rust `macro_rules!` metavariable attribute forwarding (`#[$a]`) and enclosing `mod`
//! span helpers for `crate::suppress::rust`.
//!
//! Separated from `rust.rs` to keep each module focused and `<500` executable LOC.

use super::lang::Hit;
use super::lex::{find_all, ident_at, is_ident, skip_trivia, Lexed, Zone};
use super::rust::{code_view_span, rust_attr_item, rust_attr_span};

/// Find `macro_rules!` names in `lx` whose expansion contains a metavariable attribute
/// (`#[$a]` / `#![$a]` / `#[cfg_attr(..., $a)]`).
fn attr_forwarding_macros(lx: &Lexed<'_>) -> Vec<String> {
    let mut names = Vec::new();
    let b = lx.text.as_bytes();
    for at in find_all(lx.text, 0, b.len(), "macro_rules!", false) {
        if lx.zone(at) != Zone::Code || (at > 0 && is_ident(b[at - 1])) {
            continue;
        }
        let name_at = skip_trivia(lx, at + "macro_rules!".len());
        let name_bytes = ident_at(b, name_at);
        if name_bytes.is_empty() {
            continue;
        }
        let open = skip_trivia(lx, name_at + name_bytes.len());
        let Some(&open_ch) = b.get(open) else {
            continue;
        };
        if !matches!(open_ch, b'{' | b'(' | b'[') {
            continue;
        }
        let mut depth = 1usize;
        let mut k = open + 1;
        while k < b.len() && k < open + 16_384 {
            if lx.zone(k) == Zone::Code {
                match b[k] {
                    b'{' | b'(' | b'[' => depth += 1,
                    b'}' | b')' | b']' => {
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
        let body_end = k.min(b.len());
        let forwards_attr = find_all(lx.text, open + 1, body_end, "#", false)
            .into_iter()
            .any(|hash_pos| {
                if lx.zone(hash_pos) != Zone::Code {
                    return false;
                }
                let Some((code, _, _)) = rust_attr_span(lx, hash_pos) else {
                    return false;
                };
                code.contains('$')
            });
        if forwards_attr {
            if let Ok(name) = std::str::from_utf8(name_bytes) {
                if !names.iter().any(|n| n == name) {
                    names.push(name.to_string());
                }
            }
        }
    }
    names
}

pub(super) fn rust_macro_attr_hits(lx: &Lexed<'_>, line: usize, out: &mut Vec<Hit>) {
    let line_text = lx.line(line);
    if !line_text.contains('!') || !lx.text.contains("macro_rules!") {
        return;
    }
    let macros = attr_forwarding_macros(lx);
    if macros.is_empty() {
        return;
    }
    let (from, to) = lx.line_span(line);
    let b = lx.text.as_bytes();
    for bang in find_all(lx.text, from, to, "!", false) {
        if lx.zone(bang) != Zone::Code {
            continue;
        }
        let mut end_ident = bang;
        while end_ident > from && b[end_ident - 1].is_ascii_whitespace() {
            end_ident -= 1;
        }
        let mut start_ident = end_ident;
        while start_ident > from && is_ident(b[start_ident - 1]) {
            start_ident -= 1;
        }
        let mname = &lx.text[start_ident..end_ident];
        if !macros.iter().any(|m| m == mname) {
            continue;
        }
        let open = skip_trivia(lx, bang + 1);
        let Some(&open_ch) = b.get(open) else {
            continue;
        };
        if !matches!(open_ch, b'(' | b'[' | b'{') {
            continue;
        }
        let mut depth = 1usize;
        let mut k = open + 1;
        while k < b.len() && k < open + 4096 {
            if lx.zone(k) == Zone::Code {
                match b[k] {
                    b'(' | b'[' | b'{' => depth += 1,
                    b')' | b']' | b'}' => {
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
        let Some((code, raw)) = code_view_span(lx, open + 1, k.min(b.len())) else {
            continue;
        };
        let mut found = Vec::new();
        let (mut arg_depth, mut arg_start) = (0usize, 0usize);
        let cb = code.as_bytes();
        for (idx, &byte) in cb.iter().enumerate() {
            match byte {
                b'(' | b'[' | b'{' => arg_depth += 1,
                b')' | b']' | b'}' => arg_depth = arg_depth.saturating_sub(1),
                b',' if arg_depth == 0 => {
                    rust_attr_item(
                        &code[arg_start..idx],
                        raw.get(arg_start..idx).unwrap_or(""),
                        &mut found,
                    );
                    arg_start = idx + 1;
                }
                _ => {}
            }
        }
        rust_attr_item(
            &code[arg_start..],
            raw.get(arg_start..).unwrap_or(""),
            &mut found,
        );
        let mark = format!("{mname}!({})", raw.split_whitespace().collect::<String>());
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

/// Return 1-based line numbers of every `mod <name> { ... }` block that encloses
/// `target_line_1` in a Rust source file (used by `verify-citation` to catch `#[cfg(any())]`
/// / `#[cfg(false)]` placed on an enclosing module).
pub(crate) fn rust_enclosing_mod_lines(source: &str, target_line_1: usize) -> Vec<usize> {
    let stripped = crate::syntax::strip_source("a.rs", source, crate::syntax::StripMode::CodeOnly);
    let mut stack: Vec<(usize, Option<usize>)> = Vec::new();
    let mut pending_mod: Option<usize> = None;
    let mut brace_depth = 0usize;
    for (idx, line) in stripped.kept.lines().enumerate() {
        let line_no = idx + 1;
        if line_no >= target_line_1 {
            break;
        }
        let trimmed = line.trim();
        let has_mod_kw =
            trimmed == "mod" || trimmed.starts_with("mod ") || trimmed.contains(" mod ");
        if has_mod_kw && !trimmed.ends_with(';') {
            pending_mod = Some(line_no);
        }
        for b in line.bytes() {
            match b {
                b'{' => {
                    brace_depth += 1;
                    stack.push((brace_depth, pending_mod.take()));
                }
                b'}' => {
                    while stack.last().is_some_and(|(d, _)| *d >= brace_depth) {
                        stack.pop();
                    }
                    brace_depth = brace_depth.saturating_sub(1);
                }
                b';' if pending_mod.is_some() => {
                    pending_mod = None;
                }
                _ => {}
            }
        }
    }
    stack.into_iter().filter_map(|(_, m)| m).collect()
}
