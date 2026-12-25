//! Low-level lexical literal and escape scanners for `crate::syntax`.
//!
//! Separated from `syntax.rs` to keep both modules focused and `<500` executable LOC.
//! Handles Rust raw strings and escaped char literals (`'\''`, `\xHH`, `\u{...}`),
//! C++ raw strings and C++14 numeric digit separators (`1'000`, `0xFF'FF`),
//! JavaScript/TypeScript regex literals (``/`/``), Python docstrings, Go raw backticks,
//! and PowerShell strings/here-strings.

use crate::syntax::Zone;

pub(crate) fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

pub(crate) fn line_end(b: &[u8], from: usize) -> usize {
    b[from..]
        .iter()
        .position(|c| *c == b'\n')
        .map(|p| from + p)
        .unwrap_or(b.len())
}

pub(crate) fn quoted_end(b: &[u8], open: usize, quote: u8, one_line: bool) -> usize {
    let mut j = open + 1;
    while j < b.len() {
        match b[j] {
            b'\\' => {
                if b.get(j + 1) == Some(&b'\r') && b.get(j + 2) == Some(&b'\n') {
                    j += 3;
                } else {
                    j += 2;
                }
            }
            b'\n' if one_line => return j,
            c if c == quote => return j + 1,
            _ => j += 1,
        }
    }
    b.len()
}

pub(crate) fn ps_double_end(b: &[u8], open: usize) -> usize {
    let mut j = open + 1;
    while j < b.len() {
        match b[j] {
            b'`' => j += 2,
            b'"' => return j + 1,
            _ => j += 1,
        }
    }
    b.len()
}

pub(crate) fn ps_single_end(b: &[u8], open: usize) -> usize {
    let mut j = open + 1;
    while j < b.len() {
        if b[j] == b'\'' {
            if b.get(j + 1) == Some(&b'\'') {
                j += 2;
                continue;
            }
            return j + 1;
        }
        j += 1;
    }
    b.len()
}

pub(crate) fn ps_herestring_end(b: &[u8], open: usize, quote: u8) -> Option<usize> {
    if b.get(open) != Some(&b'@') || b.get(open + 1) != Some(&quote) {
        return None;
    }
    let mut j = open + 2;
    while j < b.len() && matches!(b[j], b' ' | b'\t' | b'\r') {
        j += 1;
    }
    if b.get(j) != Some(&b'\n') {
        return None;
    }
    j += 1;
    while j < b.len() {
        if b[j] == quote && b.get(j + 1) == Some(&b'@') {
            return Some(j + 2);
        }
        j = line_end(b, j).saturating_add(1);
    }
    Some(b.len())
}

pub(crate) fn raw_backtick_end(b: &[u8], open: usize) -> usize {
    b[open + 1..]
        .iter()
        .position(|c| *c == b'`')
        .map(|p| open + 1 + p + 1)
        .unwrap_or(b.len())
}

pub(crate) fn triple_end(b: &[u8], open: usize, quote: u8) -> usize {
    let mut j = open + 3;
    while j < b.len() {
        if b[j] == b'\\' {
            if b.get(j + 1) == Some(&b'\r') && b.get(j + 2) == Some(&b'\n') {
                j += 3;
            } else {
                j += 2;
            }
        } else if b[j] == quote && b.get(j + 1) == Some(&quote) && b.get(j + 2) == Some(&quote) {
            return j + 3;
        } else {
            j += 1;
        }
    }
    b.len()
}

/// Match C++ raw string literals: `R"delim(...)delim"` (optionally prefixed with
/// `L`, `u`, `U`, or `u8`). Returns the byte offset immediately after the closing `"`.
pub(crate) fn cpp_raw_string_end(b: &[u8], i: usize) -> Option<usize> {
    if b.get(i) != Some(&b'R') || b.get(i + 1) != Some(&b'"') {
        return None;
    }
    let valid_prefix = (i >= 2
        && b[i - 2] == b'u'
        && b[i - 1] == b'8'
        && (i == 2 || !is_ident(b[i - 3])))
        || (i >= 1 && matches!(b[i - 1], b'L' | b'u' | b'U') && (i == 1 || !is_ident(b[i - 2])))
        || i == 0
        || !is_ident(b[i - 1]);
    if !valid_prefix {
        return None;
    }
    let delim_start = i + 2;
    let mut j = delim_start;
    while j < b.len() && j - delim_start <= 16 {
        match b[j] {
            b'(' => break,
            b')' | b'\\' | b' ' | b'\t' | b'\r' | b'\n' => return None,
            _ => j += 1,
        }
    }
    if b.get(j) != Some(&b'(') {
        return None;
    }
    let delim = &b[delim_start..j];
    let mut k = j + 1;
    while k < b.len() {
        if b[k] == b')'
            && b.get(k + 1..k + 1 + delim.len()) == Some(delim)
            && b.get(k + 1 + delim.len()) == Some(&b'"')
        {
            return Some(k + 2 + delim.len());
        }
        k += 1;
    }
    Some(b.len())
}

pub(crate) fn rust_raw_end(b: &[u8], i: usize) -> Option<usize> {
    if i > 0 && is_ident(b[i - 1]) {
        return None;
    }
    let mut j = i;
    if matches!(b.get(j), Some(b'b' | b'c')) {
        j += 1;
    }
    if b.get(j) != Some(&b'r') {
        return None;
    }
    j += 1;
    let hashes = b[j..].iter().take_while(|c| **c == b'#').count();
    j += hashes;
    if b.get(j) != Some(&b'"') {
        return None;
    }
    j += 1;
    while j < b.len() {
        if b[j] == b'"' && b[j + 1..].iter().take_while(|c| **c == b'#').count() >= hashes {
            return Some(j + 1 + hashes);
        }
        j += 1;
    }
    Some(b.len())
}

/// Match a Rust char or byte-char literal starting at `'`, properly handling escaped
/// quotes (`'\''`), single-byte escapes (`\\`, `\"`, `\n`, `\r`, `\t`, `\0`), `\xHH`,
/// and `\u{...}` so `'\''|'"'` never desynchronizes the lexer.
pub(crate) fn rust_char_end(b: &[u8], i: usize) -> Option<usize> {
    match b.get(i + 1)? {
        b'\\' => match b.get(i + 2)? {
            b'\'' | b'\\' | b'"' | b'n' | b'r' | b't' | b'0' => {
                (b.get(i + 3) == Some(&b'\'')).then_some(i + 4)
            }
            b'x' => {
                let d1 = b.get(i + 3)?.is_ascii_hexdigit();
                let d2 = b.get(i + 4)?.is_ascii_hexdigit();
                (d1 && d2 && b.get(i + 5) == Some(&b'\'')).then_some(i + 6)
            }
            b'u' => {
                if b.get(i + 3) != Some(&b'{') {
                    return None;
                }
                let mut k = i + 4;
                let mut hex_count = 0usize;
                while k < b.len() && k < i + 16 {
                    match b[k] {
                        b'}' => {
                            return (hex_count > 0 && b.get(k + 1) == Some(&b'\''))
                                .then_some(k + 2);
                        }
                        c if c.is_ascii_hexdigit() => hex_count += 1,
                        b'_' => {}
                        _ => return None,
                    }
                    k += 1;
                }
                None
            }
            _ => None,
        },
        b'\'' | b'\n' | b'\r' => None,
        first => {
            let len = match first {
                0x00..=0x7f => 1,
                0xc0..=0xdf => 2,
                0xe0..=0xef => 3,
                _ => 4,
            };
            (b.get(i + 1 + len) == Some(&b'\'')).then_some(i + 2 + len)
        }
    }
}

/// Returns `true` when `'` at byte `i` is a C++14 numeric digit separator (`1'000`,
/// `0xFF'FF`, `0b1010'0101`) rather than the opening quote of a character/string literal.
pub(crate) fn is_cpp_digit_sep(b: &[u8], i: usize) -> bool {
    if i == 0 || !b[i - 1].is_ascii_hexdigit() {
        return false;
    }
    if !b.get(i + 1).is_some_and(|c| c.is_ascii_hexdigit()) {
        return false;
    }
    // Walk backwards through digits/separators to confirm this token is a numeric literal
    // (avoiding false positives on JS keywords like `else'foo'` or `case'a'`).
    let mut k = i;
    let mut saw_hex_alpha = false;
    while k > 0 {
        let prev = b[k - 1];
        if prev.is_ascii_digit() || prev == b'\'' {
            k -= 1;
        } else if prev.is_ascii_hexdigit() {
            saw_hex_alpha = true;
            k -= 1;
        } else {
            break;
        }
    }
    // Hex (`0x`/`0X`) or binary (`0b`/`0B`) prefix before the digits.
    if k >= 2
        && b[k - 2] == b'0'
        && matches!(b[k - 1], b'x' | b'X' | b'b' | b'B')
        && (k == 2 || !is_ident(b[k - 3]))
    {
        return true;
    }
    // Plain decimal literal: must not have hex letters and must begin with a digit at a token boundary.
    !saw_hex_alpha && k < i && b[k].is_ascii_digit() && (k == 0 || !is_ident(b[k - 1]))
}

/// Match a JavaScript/TypeScript single-line regex literal `/pattern/flags` at `i` so
/// characters inside the regex (such as ``/`/`` or `/'/`) never open multi-line strings.
pub(crate) fn js_regex_end(b: &[u8], z: &[Zone], i: usize) -> Option<usize> {
    if b.get(i) != Some(&b'/') {
        return None;
    }
    let next = b.get(i + 1).copied()?;
    if matches!(next, b'/' | b'*' | b'\n' | b'\r') {
        return None;
    }
    if !can_precede_regex(b, z, i) {
        return None;
    }
    let mut j = i + 1;
    let mut in_class = false;
    while j < b.len() {
        match b[j] {
            b'\n' | b'\r' => return None,
            b'\\' => {
                let esc = b.get(j + 1).copied()?;
                if matches!(esc, b'\n' | b'\r') {
                    return None;
                }
                j += 2;
            }
            b'[' => {
                in_class = true;
                j += 1;
            }
            b']' if in_class => {
                in_class = false;
                j += 1;
            }
            b'/' if !in_class => {
                j += 1;
                while j < b.len() && b[j].is_ascii_alphabetic() {
                    j += 1;
                }
                return Some(j);
            }
            _ => j += 1,
        }
    }
    None
}

fn can_precede_regex(b: &[u8], z: &[Zone], i: usize) -> bool {
    let mut p = i;
    while p > 0 {
        let prev = p - 1;
        if b[prev].is_ascii_whitespace() || z[prev] == Zone::Comment {
            p -= 1;
            continue;
        }
        let ch = b[prev];
        if ch == b'<' && prev + 1 == i {
            // JSX closing tag `</tag>`.
            return false;
        }
        if (ch == b'+' && prev > 0 && b[prev - 1] == b'+')
            || (ch == b'-' && prev > 0 && b[prev - 1] == b'-')
        {
            return false;
        }
        if matches!(
            ch,
            b'(' | b'['
                | b'{'
                | b','
                | b';'
                | b':'
                | b'='
                | b'!'
                | b'?'
                | b'&'
                | b'|'
                | b'^'
                | b'~'
                | b'+'
                | b'-'
                | b'*'
                | b'%'
                | b'<'
                | b'>'
        ) {
            return true;
        }
        if is_ident(ch) {
            let mut start = prev;
            while start > 0 && is_ident(b[start - 1]) {
                start -= 1;
            }
            return matches!(
                &b[start..=prev],
                b"return"
                    | b"case"
                    | b"throw"
                    | b"in"
                    | b"of"
                    | b"typeof"
                    | b"void"
                    | b"delete"
                    | b"new"
                    | b"yield"
                    | b"await"
                    | b"else"
                    | b"do"
            );
        }
        return false;
    }
    true
}

/// Returns `true` when byte offset `quote_pos` begins a standalone Python statement (only
/// horizontal whitespace and an optional valid string prefix like `r`, `u`, `f`, `b`, `fr`,
/// `rf`, `rb`, `br` precede it on the line).
pub(crate) fn is_python_docstring_start(b: &[u8], quote_pos: usize) -> bool {
    let mut k = quote_pos;
    let mut prefix = [0u8; 2];
    let mut prefix_len = 0usize;
    while k > 0
        && prefix_len < 2
        && matches!(
            b[k - 1],
            b'r' | b'R' | b'u' | b'U' | b'f' | b'F' | b'b' | b'B'
        )
    {
        k -= 1;
        prefix[prefix_len] = b[k].to_ascii_lowercase();
        prefix_len += 1;
    }
    if prefix_len == 2 {
        let pair = [prefix[1], prefix[0]];
        if !matches!(&pair, b"fr" | b"rf" | b"rb" | b"br") {
            return false;
        }
    }
    if k > 0 && is_ident(b[k - 1]) {
        return false;
    }
    while k > 0 && matches!(b[k - 1], b' ' | b'\t') {
        k -= 1;
    }
    k == 0 || b[k - 1] == b'\n'
}
