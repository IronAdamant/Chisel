//! Polyglot constant, enum variant/discriminant, default-initializer, and state-reset
//! extraction for Law G5 `chisel bijection-diff`.
//!
//! Separated from `bijection.rs` to keep each module focused and `<500` executable LOC.
//! Operates on comment-stripped source (`crate::syntax::strip_source`) across Rust, C/C++,
//! Go, TypeScript/JavaScript, and Python.

use crate::bijection::{canonicalize_value_for, eval_int_expr_with, BijectionItem};
use crate::syntax::{strip_source, StripMode};

fn valid_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn push_item(
    items: &mut Vec<BijectionItem>,
    kind: &'static str,
    name: &str,
    raw_val: &str,
    line: usize,
    c_octal: bool,
) {
    let name = name.trim();
    let raw_clean = raw_val.trim().trim_end_matches([';', ',']).trim();
    if !valid_ident(name) || raw_clean.is_empty() {
        return;
    }
    items.push(BijectionItem {
        kind,
        name: name.to_string(),
        raw_value: raw_clean.to_string(),
        canonical_value: canonicalize_value_for(raw_clean, c_octal),
        line,
    });
}

/// Extract constants, enum variants/discriminants, default initializers, and state-reset
/// assignments from `source` after stripping comments across Rust/C/C++/Go/TS/Python.
pub fn extract_items(path: &str, source: &str) -> Vec<BijectionItem> {
    let stripped = strip_source(path, source, StripMode::CodeAndStrings);
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let lines: Vec<&str> = stripped.kept.lines().collect();
    let mut items = Vec::new();

    match ext.as_str() {
        "rs" => extract_rust(&lines, &mut items),
        "c" | "h" | "hh" | "cc" | "cpp" | "cxx" | "hpp" | "hxx" | "inl" | "ipp" => {
            extract_c_cpp(&lines, &mut items);
        }
        "go" => extract_go(&lines, &mut items),
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => extract_ts_js(&lines, &mut items),
        "py" | "pyi" | "pyw" => extract_python(&lines, &mut items),
        _ => extract_c_cpp(&lines, &mut items),
    }
    items
}

fn consume_enum_line(
    slice: &str,
    line_no: usize,
    next_disc: &mut i128,
    items: &mut Vec<BijectionItem>,
    c_octal: bool,
) -> bool {
    let before_close = slice.split('}').next().unwrap_or(slice);
    for part in before_close.split(',') {
        extract_enum_entry(part.trim(), line_no, next_disc, items, c_octal);
    }
    slice.contains('}')
}

fn extract_rust(lines: &[&str], items: &mut Vec<BijectionItem>) {
    let mut in_enum = false;
    let mut pending_enum = false;
    let mut next_disc: i128 = 0;
    let mut in_reset_or_default = false;
    let mut brace_depth: i32 = 0;

    for (idx, raw) in lines.iter().enumerate() {
        let line_no = idx + 1;
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        let body = strip_rust_vis(t);
        if pending_enum {
            if let Some((_, inside)) = t.split_once('{') {
                pending_enum = false;
                next_disc = 0;
                in_enum = !consume_enum_line(inside, line_no, &mut next_disc, items, false);
                continue;
            }
            if !t.starts_with("where ") && !t.starts_with('#') {
                pending_enum = false;
            }
        }
        if let Some(rest) = body
            .strip_prefix("const ")
            .or_else(|| body.strip_prefix("static "))
        {
            let rest = rest.strip_prefix("mut ").unwrap_or(rest).trim();
            if let Some((lhs, rhs)) = rest.split_once('=') {
                let name = lhs.split(':').next().unwrap_or("").trim();
                push_item(items, "constant", name, rhs, line_no, false);
                continue;
            }
        }
        if body.starts_with("enum ") {
            if let Some((_, inside)) = t.split_once('{') {
                next_disc = 0;
                in_enum = !consume_enum_line(inside, line_no, &mut next_disc, items, false);
            } else if !t.ends_with(';') {
                pending_enum = true;
            }
            continue;
        }
        if in_enum {
            if t.starts_with('}') {
                in_enum = false;
                continue;
            }
            if consume_enum_line(t, line_no, &mut next_disc, items, false) {
                in_enum = false;
            }
            continue;
        }
        if (body.starts_with("fn default(")
            || body.starts_with("fn reset(")
            || body.starts_with("fn new("))
            && t.contains('{')
        {
            in_reset_or_default = true;
            brace_depth = brace_delta(t);
            continue;
        }
        if in_reset_or_default {
            brace_depth += brace_delta(t);
            if let Some(rest) = t.strip_prefix("self.") {
                if let Some((lhs, rhs)) = rest.split_once('=') {
                    if !rhs.starts_with('=') {
                        push_item(items, "state_reset", lhs.trim(), rhs, line_no, false);
                    }
                }
            } else if let Some((lhs, rhs)) = t.split_once(':') {
                let name = lhs.trim();
                if valid_ident(name) && !rhs.trim_start().starts_with(':') {
                    push_item(items, "default_init", name, rhs, line_no, false);
                }
            }
            if brace_depth <= 0 {
                in_reset_or_default = false;
            }
        }
    }
}

fn strip_rust_vis(t: &str) -> &str {
    if let Some(rest) = t.strip_prefix("pub(") {
        if let Some((_, after)) = rest.split_once(')') {
            return after.trim_start();
        }
    }
    t.strip_prefix("pub ").map(str::trim_start).unwrap_or(t)
}

fn extract_c_cpp(lines: &[&str], items: &mut Vec<BijectionItem>) {
    let mut in_enum = false;
    let mut pending_enum = false;
    let mut next_disc: i128 = 0;
    let mut in_struct = false;
    let mut struct_depth: i32 = 0;
    for (idx, raw) in lines.iter().enumerate() {
        let line_no = idx + 1;
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        if pending_enum {
            if let Some((_, inside)) = t.split_once('{') {
                pending_enum = false;
                next_disc = 0;
                in_enum = !consume_enum_line(inside, line_no, &mut next_disc, items, true);
                continue;
            }
            pending_enum = false;
        }
        if let Some(rest) = t.strip_prefix("#define ") {
            let rest = rest.trim_start();
            let mut parts = rest.splitn(2, |c: char| c.is_ascii_whitespace());
            if let (Some(name), Some(val)) = (parts.next(), parts.next()) {
                if !name.contains('(') {
                    push_item(items, "constant", name, val, line_no, true);
                }
            }
            continue;
        }
        if t.starts_with("enum ") || t.starts_with("typedef enum") {
            if let Some((_, inside)) = t.split_once('{') {
                next_disc = 0;
                in_enum = !consume_enum_line(inside, line_no, &mut next_disc, items, true);
            } else if !t.ends_with(';') {
                pending_enum = true;
            }
            continue;
        }
        if in_enum {
            if t.starts_with('}') {
                in_enum = false;
                continue;
            }
            if consume_enum_line(t, line_no, &mut next_disc, items, true) {
                in_enum = false;
            }
            continue;
        }
        if (t.starts_with("struct ") || t.starts_with("class ")) && t.contains('{') {
            in_struct = true;
            struct_depth = brace_delta(t);
            continue;
        }
        if (t.contains("constexpr ") || t.starts_with("const ") || t.starts_with("static const "))
            && t.contains('=')
        {
            if let Some((lhs, rhs)) = t.split_once('=') {
                if let Some(name) = lhs.split_whitespace().last() {
                    let clean = name.trim_matches(['*', '&']);
                    push_item(items, "constant", clean, rhs, line_no, true);
                }
            }
            continue;
        }
        if in_struct {
            struct_depth += brace_delta(t);
            if !t.contains('(') && t.ends_with(';') {
                if let Some((lhs, rhs)) = t.split_once('=') {
                    if !rhs.starts_with('=') {
                        if let Some(name) = lhs.split_whitespace().last() {
                            push_item(
                                items,
                                "default_init",
                                name.trim_matches(['*', '&']),
                                rhs,
                                line_no,
                                true,
                            );
                        }
                    }
                }
            }
            if struct_depth <= 0 {
                in_struct = false;
            }
            continue;
        }
        if let Some((lhs, rhs)) = t.split_once('=') {
            if !rhs.starts_with('=') {
                if let Some(field) = lhs.trim().rsplit_once("->").map(|(_, f)| f) {
                    push_item(items, "state_reset", field.trim(), rhs, line_no, true);
                }
            }
        }
    }
}

fn extract_go(lines: &[&str], items: &mut Vec<BijectionItem>) {
    let mut in_const_block = false;
    let mut iota_val: i128 = 0;
    for (idx, raw) in lines.iter().enumerate() {
        let line_no = idx + 1;
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with("const (") || t == "const(" {
            in_const_block = true;
            iota_val = 0;
            continue;
        }
        if in_const_block {
            if t.starts_with(')') {
                in_const_block = false;
                continue;
            }
            if let Some((lhs, rhs)) = t.split_once('=') {
                let name = lhs.split_whitespace().next().unwrap_or("");
                let resolved = rhs.replace("iota", &iota_val.to_string());
                push_item(items, "constant", name, &resolved, line_no, true);
            } else if valid_ident(t) {
                push_item(
                    items,
                    "enum_variant",
                    t,
                    &iota_val.to_string(),
                    line_no,
                    true,
                );
            }
            iota_val += 1;
            continue;
        }
        if let Some(rest) = t.strip_prefix("const ") {
            if let Some((lhs, rhs)) = rest.split_once('=') {
                let name = lhs.split_whitespace().next().unwrap_or("");
                push_item(items, "constant", name, rhs, line_no, true);
            }
        }
    }
}

fn extract_ts_js(lines: &[&str], items: &mut Vec<BijectionItem>) {
    let mut in_enum = false;
    let mut pending_enum = false;
    let mut next_disc: i128 = 0;
    for (idx, raw) in lines.iter().enumerate() {
        let line_no = idx + 1;
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        if pending_enum {
            if let Some((_, inside)) = t.split_once('{') {
                pending_enum = false;
                next_disc = 0;
                in_enum = !consume_enum_line(inside, line_no, &mut next_disc, items, false);
                continue;
            }
            pending_enum = false;
        }
        let body = t.strip_prefix("export ").map(str::trim_start).unwrap_or(t);
        if body.starts_with("enum ") {
            if let Some((_, inside)) = t.split_once('{') {
                next_disc = 0;
                in_enum = !consume_enum_line(inside, line_no, &mut next_disc, items, false);
            } else if !t.ends_with(';') {
                pending_enum = true;
            }
            continue;
        }
        if in_enum {
            if t.starts_with('}') {
                in_enum = false;
                continue;
            }
            if consume_enum_line(t, line_no, &mut next_disc, items, false) {
                in_enum = false;
            }
            continue;
        }
        if let Some(rest) = body.strip_prefix("const ") {
            if let Some((lhs, rhs)) = rest.split_once('=') {
                let name = lhs.split(':').next().unwrap_or("").trim();
                push_item(items, "constant", name, rhs, line_no, false);
            }
        } else if let Some(rest) = t.strip_prefix("this.") {
            if let Some((lhs, rhs)) = rest.split_once('=') {
                if !rhs.starts_with('=') {
                    push_item(items, "state_reset", lhs.trim(), rhs, line_no, false);
                }
            }
        }
    }
}

fn extract_python(lines: &[&str], items: &mut Vec<BijectionItem>) {
    let mut in_enum_class = false;
    for (idx, raw) in lines.iter().enumerate() {
        let line_no = idx + 1;
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        if !raw.starts_with([' ', '\t']) {
            in_enum_class = t.starts_with("class ") && t.contains("Enum");
            if let Some((lhs, rhs)) = t.split_once('=') {
                if !rhs.starts_with('=') {
                    let name = lhs.split(':').next().unwrap_or("").trim();
                    let is_upper = name
                        .chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
                    if is_upper || lhs.contains("Final") {
                        push_item(items, "constant", name, rhs, line_no, false);
                    }
                }
            }
            continue;
        }
        if in_enum_class {
            if let Some((lhs, rhs)) = t.split_once('=') {
                if !rhs.starts_with('=') {
                    push_item(items, "enum_variant", lhs.trim(), rhs, line_no, false);
                }
            }
        } else if let Some(rest) = t.strip_prefix("self.") {
            if let Some((lhs, rhs)) = rest.split_once('=') {
                if !rhs.starts_with('=') {
                    push_item(items, "state_reset", lhs.trim(), rhs, line_no, false);
                }
            }
        }
    }
}

fn extract_enum_entry(
    entry: &str,
    line_no: usize,
    next_disc: &mut i128,
    items: &mut Vec<BijectionItem>,
    c_octal: bool,
) {
    let clean = entry.trim().trim_end_matches(',').trim();
    if clean.is_empty() || clean.starts_with('#') || clean.starts_with('@') {
        return;
    }
    if let Some((lhs, rhs)) = clean.split_once('=') {
        let name = lhs.trim();
        let rhs = rhs.trim();
        if valid_ident(name) {
            if let Some(val) = eval_int_expr_with(rhs, c_octal) {
                *next_disc = val + 1;
            }
            push_item(items, "enum_variant", name, rhs, line_no, c_octal);
        }
    } else if valid_ident(clean) {
        let val = *next_disc;
        *next_disc += 1;
        push_item(
            items,
            "enum_variant",
            clean,
            &val.to_string(),
            line_no,
            c_octal,
        );
    }
}

fn brace_delta(line: &str) -> i32 {
    line.bytes().fold(0i32, |acc, b| match b {
        b'{' => acc + 1,
        b'}' => acc - 1,
        _ => acc,
    })
}
