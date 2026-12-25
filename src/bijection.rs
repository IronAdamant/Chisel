//! Law G5 1-to-1 reference-implementation constant, enum, default-initializer, and
//! state-reset bijection checker (`chisel bijection-diff`).
//!
//! First principles: hand-transcribing magic constants, enum discriminants, default
//! initializers, or state-reset assignments from a reference implementation (e.g. a C/C++
//! header) into a port (e.g. Rust, Go, TypeScript, Python) silently introduces off-by-one
//! or missing-variant bugs. This module canonicalizes numeric/hex/bitmask values and reports
//! an exact 1-to-1 structural diff (`missing_in_target`, `extra_in_target`, `value_mismatches`)
//! over items extracted by `crate::bijection_extract::extract_items`.

pub use crate::bijection_extract::extract_items;
use crate::json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// One extracted constant, enum variant, default initializer, or state-reset field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BijectionItem {
    pub kind: &'static str,
    pub name: String,
    pub raw_value: String,
    pub canonical_value: String,
    pub line: usize,
}

/// Value mismatch between matched names in `--ref` and `--target`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValueMismatch {
    pub name: String,
    pub kind: &'static str,
    pub ref_value: String,
    pub target_value: String,
    pub ref_line: usize,
    pub target_line: usize,
}

/// Complete report for `chisel bijection-diff`.
#[derive(Clone, Debug)]
pub struct BijectionReport {
    pub status: &'static str,
    pub ref_path: String,
    pub target_path: String,
    pub normalize_names: bool,
    pub matched_count: usize,
    pub missing_in_target: Vec<BijectionItem>,
    pub extra_in_target: Vec<BijectionItem>,
    pub value_mismatches: Vec<ValueMismatch>,
    pub error: Option<String>,
}

impl BijectionReport {
    pub fn passed(&self) -> bool {
        self.status == "match"
    }

    pub fn to_value(&self) -> Value {
        let clean = |s: &str| crate::sanitize::sanitize_untrusted_text(s);
        let item_val = |it: &BijectionItem, val_key: &str| {
            Value::object(vec![
                ("name".into(), Value::String(it.name.clone())),
                ("kind".into(), Value::String(it.kind.into())),
                (val_key.into(), Value::String(clean(&it.raw_value))),
                ("line".into(), Value::Int(it.line as i64)),
            ])
        };
        let mut pairs = vec![
            ("schema_version".into(), Value::Int(1)),
            ("status".into(), Value::String(self.status.into())),
            ("ref".into(), Value::String(self.ref_path.clone())),
            ("target".into(), Value::String(self.target_path.clone())),
            ("normalize_names".into(), Value::Bool(self.normalize_names)),
            (
                "matched_count".into(),
                Value::Int(self.matched_count as i64),
            ),
            (
                "missing_in_target".into(),
                Value::Array(
                    self.missing_in_target
                        .iter()
                        .map(|it| item_val(it, "ref_value"))
                        .collect(),
                ),
            ),
            (
                "extra_in_target".into(),
                Value::Array(
                    self.extra_in_target
                        .iter()
                        .map(|it| item_val(it, "target_value"))
                        .collect(),
                ),
            ),
            (
                "value_mismatches".into(),
                Value::Array(
                    self.value_mismatches
                        .iter()
                        .map(|m| {
                            Value::object(vec![
                                ("name".into(), Value::String(m.name.clone())),
                                ("kind".into(), Value::String(m.kind.into())),
                                ("ref_value".into(), Value::String(clean(&m.ref_value))),
                                ("target_value".into(), Value::String(clean(&m.target_value))),
                                ("ref_line".into(), Value::Int(m.ref_line as i64)),
                                ("target_line".into(), Value::Int(m.target_line as i64)),
                            ])
                        })
                        .collect(),
                ),
            ),
        ];
        if let Some(err) = &self.error {
            pairs.push(("error".into(), Value::String(err.clone())));
        }
        Value::object(pairs)
    }
}

/// Normalize identifier casing (`ErrTimeout` / `ERR_TIMEOUT` -> `err_timeout`) when requested.
pub fn normalize_ident_key(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    let mut prev_lower = false;
    for ch in name.chars() {
        if ch == '_' || ch == '-' || ch == '.' {
            if !out.ends_with('_') && !out.is_empty() {
                out.push('_');
            }
            prev_lower = false;
            continue;
        }
        if ch.is_ascii_uppercase() && prev_lower && !out.ends_with('_') {
            out.push('_');
        }
        out.push(ch.to_ascii_lowercase());
        prev_lower = ch.is_ascii_lowercase() || ch.is_ascii_digit();
    }
    out
}

/// Canonicalize a literal/constant expression into an exact comparable representation.
pub fn canonicalize_value(raw: &str) -> String {
    canonicalize_value_for(raw, false)
}

/// Canonicalize a literal/constant expression, honoring C/C++/Go leading-zero octal
/// literals (`0755` == `0o755` == `493`) when `c_octal` is `true`.
pub fn canonicalize_value_for(raw: &str, c_octal: bool) -> String {
    let cleaned = raw.trim().trim_end_matches([';', ',']).trim().to_string();
    if let Some(val) = eval_int_expr_with(&cleaned, c_octal) {
        return format!("int:{val}");
    }
    match cleaned.as_str() {
        "true" | "True" => "bool:true".into(),
        "false" | "False" => "bool:false".into(),
        "None" | "null" | "NULL" | "nullptr" | "nil" => "null".into(),
        _ => cleaned.split_whitespace().collect::<Vec<_>>().join(" "),
    }
}

pub fn eval_int_expr(raw: &str) -> Option<i128> {
    eval_int_expr_with(raw, false)
}

pub fn eval_int_expr_with(raw: &str, c_octal: bool) -> Option<i128> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if s.starts_with('(') && s.ends_with(')') && parens_wrap_whole(s) {
        return eval_int_expr_with(&s[1..s.len() - 1], c_octal);
    }
    for ops in [
        &["|", "^", "&"][..],
        &["<<", ">>"][..],
        &["+", "-"][..],
        &["*"][..],
    ] {
        if let Some((lhs, op, rhs)) = split_top_level_op(s, ops) {
            let a = eval_int_expr_with(lhs, c_octal)?;
            let b = eval_int_expr_with(rhs, c_octal)?;
            return match op {
                "|" => Some(a | b),
                "^" => Some(a ^ b),
                "&" => Some(a & b),
                "<<" if (0..128).contains(&b) => a.checked_shl(b as u32),
                ">>" if (0..128).contains(&b) => a.checked_shr(b as u32),
                "+" => a.checked_add(b),
                "-" => a.checked_sub(b),
                "*" => a.checked_mul(b),
                _ => None,
            };
        }
    }
    if let Some(rest) = s.strip_prefix('-') {
        return eval_int_expr_with(rest, c_octal)?.checked_neg();
    }
    if let Some(rest) = s.strip_prefix('~').or_else(|| s.strip_prefix('!')) {
        return Some(!eval_int_expr_with(rest, c_octal)?);
    }
    parse_int_literal(s, c_octal)
}

fn parens_wrap_whole(s: &str) -> bool {
    let mut depth = 0i32;
    for (idx, b) in s.bytes().enumerate() {
        if b == b'(' {
            depth += 1;
        } else if b == b')' {
            depth -= 1;
            if depth == 0 && idx + 1 < s.len() {
                return false;
            }
        }
    }
    depth == 0
}

fn split_top_level_op<'a>(
    s: &'a str,
    ops: &[&'static str],
) -> Option<(&'a str, &'static str, &'a str)> {
    let bytes = s.as_bytes();
    let mut depth = 0i32;
    let mut i = bytes.len();
    while i > 0 {
        i -= 1;
        match bytes[i] {
            b')' => depth += 1,
            b'(' => depth -= 1,
            _ if depth == 0 => {
                for &op in ops {
                    let len = op.len();
                    if i + len <= bytes.len() && &s[i..i + len] == op {
                        let lhs = s[..i].trim();
                        let rhs = s[i + len..].trim();
                        if !lhs.is_empty() && !rhs.is_empty() {
                            return Some((lhs, op, rhs));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_int_literal(raw: &str, c_octal: bool) -> Option<i128> {
    let s = raw.trim().replace('_', "");
    let s = strip_int_suffix(&s);
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return i128::from_str_radix(hex, 16).ok();
    }
    if let Some(bin) = s.strip_prefix("0b").or_else(|| s.strip_prefix("0B")) {
        return i128::from_str_radix(bin, 2).ok();
    }
    if let Some(oct) = s.strip_prefix("0o").or_else(|| s.strip_prefix("0O")) {
        return i128::from_str_radix(oct, 8).ok();
    }
    if c_octal
        && s.len() > 1
        && s.starts_with('0')
        && s[1..].bytes().all(|b| (b'0'..=b'7').contains(&b))
    {
        return i128::from_str_radix(&s[1..], 8).ok();
    }
    s.parse::<i128>().ok()
}

fn strip_int_suffix(s: &str) -> &str {
    const SUFFIXES: [&str; 16] = [
        "u128", "i128", "usize", "isize", "u64", "i64", "u32", "i32", "u16", "i16", "u8", "i8",
        "ULL", "ull", "UL", "ul",
    ];
    for suf in SUFFIXES {
        if let Some(stem) = s.strip_suffix(suf) {
            if !stem.is_empty() {
                return stem;
            }
        }
    }
    s.trim_end_matches(['u', 'U', 'l', 'L'])
}

/// Perform 1-to-1 structural bijection comparison between `--ref` and `--target`.
pub fn bijection_diff(
    ref_path: &Path,
    target_path: &Path,
    normalize_names: bool,
) -> BijectionReport {
    let ref_label = ref_path.to_string_lossy().replace('\\', "/");
    let target_label = target_path.to_string_lossy().replace('\\', "/");
    let ref_src = match fs::read_to_string(ref_path) {
        Ok(s) => s,
        Err(e) => {
            return fail_bijection(
                ref_label,
                target_label,
                normalize_names,
                format!("read ref: {e}"),
            );
        }
    };
    let target_src = match fs::read_to_string(target_path) {
        Ok(s) => s,
        Err(e) => {
            return fail_bijection(
                ref_label,
                target_label,
                normalize_names,
                format!("read target: {e}"),
            );
        }
    };

    let ref_items = extract_items(&ref_label, &ref_src);
    let target_items = extract_items(&target_label, &target_src);
    if ref_items.is_empty()
        && target_items.is_empty()
        && (!ref_src.trim().is_empty() || !target_src.trim().is_empty())
    {
        return fail_bijection(
            ref_label,
            target_label,
            normalize_names,
            "extracted 0 comparable items from non-empty source file(s); refusing silent match"
                .into(),
        );
    }
    let key_of = |name: &str| {
        if normalize_names {
            normalize_ident_key(name)
        } else {
            name.to_string()
        }
    };

    let mut ref_map: BTreeMap<String, BijectionItem> = BTreeMap::new();
    for item in ref_items {
        ref_map.insert(key_of(&item.name), item);
    }
    let mut target_map: BTreeMap<String, BijectionItem> = BTreeMap::new();
    for item in target_items {
        target_map.insert(key_of(&item.name), item);
    }

    let mut matched_count = 0usize;
    let mut missing_in_target = Vec::new();
    let mut extra_in_target = Vec::new();
    let mut value_mismatches = Vec::new();

    for (key, r_item) in &ref_map {
        match target_map.get(key) {
            None => missing_in_target.push(r_item.clone()),
            Some(t_item) => {
                if r_item.canonical_value == t_item.canonical_value {
                    matched_count += 1;
                } else {
                    value_mismatches.push(ValueMismatch {
                        name: r_item.name.clone(),
                        kind: r_item.kind,
                        ref_value: r_item.raw_value.clone(),
                        target_value: t_item.raw_value.clone(),
                        ref_line: r_item.line,
                        target_line: t_item.line,
                    });
                }
            }
        }
    }
    for (key, t_item) in &target_map {
        if !ref_map.contains_key(key) {
            extra_in_target.push(t_item.clone());
        }
    }

    let drift = !missing_in_target.is_empty()
        || !extra_in_target.is_empty()
        || !value_mismatches.is_empty();
    BijectionReport {
        status: if drift { "drift" } else { "match" },
        ref_path: ref_label,
        target_path: target_label,
        normalize_names,
        matched_count,
        missing_in_target,
        extra_in_target,
        value_mismatches,
        error: None,
    }
}

fn fail_bijection(
    ref_path: String,
    target_path: String,
    normalize_names: bool,
    err: String,
) -> BijectionReport {
    BijectionReport {
        status: "drift",
        ref_path,
        target_path,
        normalize_names,
        matched_count: 0,
        missing_in_target: Vec::new(),
        extra_in_target: Vec::new(),
        value_mismatches: Vec::new(),
        error: Some(err),
    }
}
