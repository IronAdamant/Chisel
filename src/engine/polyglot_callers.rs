//! Polyglot cross-file caller resolution for Python, TypeScript/JavaScript, and Go.
//!
//! First principles: unlike Rust/C/C++ crate/header graphs, Python, TS/JS, and Go each enforce
//! distinct module visibility and import binding rules:
//! - Python binds imported symbols or module aliases via absolute/relative `import`/`from` statements.
//! - TS/JS binds named, default, namespace (`* as`), and CommonJS `require(...)` imports via relative paths.
//! - Go shares all identifiers across files in the same package directory, and exposes only
//!   uppercase-initial identifiers across package boundaries via package import paths.

use crate::extract::{self, calls::call_sites_scoped};
use std::collections::BTreeSet;

/// Resolved binding between a candidate caller file and a target symbol in `target_file`.
#[derive(Debug, Default)]
pub(super) struct PolyglotBinding {
    pub reachable: bool,
    /// Local bare function names that refer directly to `target_sym`.
    pub direct_names: BTreeSet<String>,
    /// Module / namespace / package qualifiers whose `<alias>.<target_sym>(...)` calls `target_sym`.
    pub module_aliases: BTreeSet<String>,
    /// True for wildcard / dot imports (`from mod import *`, Go `import . "pkg"`).
    pub wildcard: bool,
}

impl PolyglotBinding {
    pub(super) fn call_names<'a>(&'a self, bare_target: &'a str) -> Vec<&'a str> {
        let mut names: Vec<&str> = self.direct_names.iter().map(String::as_str).collect();
        if (self.wildcard || !self.module_aliases.is_empty()) && !names.contains(&bare_target) {
            names.push(bare_target);
        }
        names
    }
}

pub(super) fn is_polyglot(lang: Option<&str>) -> bool {
    matches!(lang, Some("python" | "javascript" | "typescript" | "go"))
}

pub(super) fn same_polyglot_family(a: Option<&str>, b: Option<&str>) -> bool {
    matches!(
        (a, b),
        (Some("python"), Some("python"))
            | (Some("go"), Some("go"))
            | (
                Some("javascript" | "typescript"),
                Some("javascript" | "typescript")
            )
    )
}

/// Strip `# ...` comments outside string literals for Python call-site scanning.
pub(super) fn strip_python_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let bytes = line.as_bytes();
        let mut i = 0usize;
        let mut quote: Option<u8> = None;
        let mut end = bytes.len();
        while i < bytes.len() {
            let b = bytes[i];
            if let Some(q) = quote {
                if b == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if b == q {
                    quote = None;
                }
            } else if b == b'\'' || b == b'"' {
                quote = Some(b);
            } else if b == b'#' {
                end = i;
                break;
            }
            i += 1;
        }
        out.push_str(&line[..end]);
        out.push('\n');
    }
    out
}

/// Resolve whether `cand` imports or shares a package with `target_file` for `target_sym`.
pub(super) fn resolve_polyglot_binding(
    cand: &str,
    cand_text: &str,
    target_file: &str,
    target_text: &str,
    target_sym: &str,
    lang: &str,
) -> PolyglotBinding {
    let bare = target_sym.rsplit('.').next().unwrap_or(target_sym);
    if cand == target_file {
        let mut b = PolyglotBinding {
            reachable: true,
            ..PolyglotBinding::default()
        };
        b.direct_names.insert(bare.to_string());
        if lang == "python" {
            b.module_aliases.insert("self".to_string());
            b.module_aliases.insert("cls".to_string());
        }
        return b;
    }
    match lang {
        "python" => python_binding(cand, cand_text, target_file, bare),
        "javascript" | "typescript" => js_ts_binding(cand, cand_text, target_file, bare),
        "go" => go_binding(cand, cand_text, target_file, target_text, bare),
        _ => PolyglotBinding::default(),
    }
}

/// Check if `body` invokes `bare_target` via any valid binding in `binding`.
pub(super) fn polyglot_body_calls_target(
    body: &str,
    lang: &str,
    bare_target: &str,
    binding: &PolyglotBinding,
) -> bool {
    if !binding.reachable {
        return false;
    }
    let cleaned = if lang == "python" {
        strip_python_comments(body)
    } else {
        body.to_string()
    };
    let sites = call_sites_scoped(&cleaned);
    for local in &binding.direct_names {
        if sites.get(local.as_str()).is_some_and(|s| s.free) {
            return true;
        }
    }
    if binding.wildcard && sites.get(bare_target).is_some_and(|s| s.free) {
        return true;
    }
    if !binding.module_aliases.is_empty() {
        if let Some(site) = sites.get(bare_target) {
            if site.method
                && site
                    .recvs
                    .iter()
                    .any(|r| binding.module_aliases.contains(r))
            {
                return true;
            }
        }
    }
    false
}

fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map(|(d, _)| d).unwrap_or("")
}

fn python_matches_module(cand: &str, target_file: &str, module: &str) -> bool {
    let target = target_file.replace('\\', "/");
    let m = module.trim();
    if m.is_empty() {
        return false;
    }
    if m.starts_with('.') {
        let dots = m.chars().take_while(|c| *c == '.').count();
        let rest = &m[dots..];
        let mut parts: Vec<&str> = dir_of(cand).split('/').filter(|s| !s.is_empty()).collect();
        for _ in 1..dots {
            parts.pop();
        }
        for seg in rest.split('.').filter(|s| !s.is_empty()) {
            parts.push(seg);
        }
        let stem = parts.join("/");
        if stem.is_empty() {
            return target == "__init__.py";
        }
        return target == format!("{stem}.py") || target == format!("{stem}/__init__.py");
    }
    if extract::matches_import_path(&target, m) {
        return true;
    }
    let init = format!("{}/__init__.py", m.replace('.', "/"));
    target == init || target.ends_with(&format!("/{init}"))
}

fn python_binding(cand: &str, text: &str, target_file: &str, bare: &str) -> PolyglotBinding {
    let mut b = PolyglotBinding::default();
    let cleaned = strip_python_comments(text);
    // Join parenthesized multi-line `from x import (\n a, b\n)` into logical statements.
    let mut stmts: Vec<String> = Vec::new();
    let mut acc = String::new();
    let mut parens = 0i32;
    for raw in cleaned.lines() {
        let t = raw.trim();
        if t.is_empty() && parens == 0 {
            continue;
        }
        if !acc.is_empty() {
            acc.push(' ');
        }
        acc.push_str(t);
        parens += t.chars().filter(|c| *c == '(').count() as i32;
        parens -= t.chars().filter(|c| *c == ')').count() as i32;
        if parens <= 0 {
            parens = 0;
            stmts.push(std::mem::take(&mut acc));
        }
    }
    if !acc.is_empty() {
        stmts.push(acc);
    }

    for stmt in stmts {
        let t = stmt.trim();
        if let Some(rest) = t.strip_prefix("from ") {
            let Some((module, items_raw)) = rest.split_once(" import ") else {
                continue;
            };
            let module = module.trim();
            let items = items_raw
                .trim()
                .trim_start_matches('(')
                .trim_end_matches(')');
            if python_matches_module(cand, target_file, module) {
                for raw_item in items.split(',') {
                    let item = raw_item.trim();
                    if item.is_empty() {
                        continue;
                    }
                    if item == "*" {
                        b.reachable = true;
                        b.wildcard = true;
                        continue;
                    }
                    let (orig, alias) = match item.split_once(" as ") {
                        Some((o, a)) => (o.trim(), a.trim()),
                        None => (item, item),
                    };
                    if orig == bare {
                        b.reachable = true;
                        b.direct_names.insert(alias.to_string());
                    }
                }
            } else {
                // `from pkg import mod [as m]` or `from . import mod [as m]`
                for raw_item in items.split(',') {
                    let item = raw_item.trim();
                    if item.is_empty() || item == "*" {
                        continue;
                    }
                    let (orig, alias) = match item.split_once(" as ") {
                        Some((o, a)) => (o.trim(), a.trim()),
                        None => (item, item),
                    };
                    let joined = if module.ends_with('.') {
                        format!("{module}{orig}")
                    } else {
                        format!("{module}.{orig}")
                    };
                    if python_matches_module(cand, target_file, &joined) {
                        b.reachable = true;
                        b.module_aliases.insert(alias.to_string());
                    }
                }
            }
        } else if let Some(rest) = t.strip_prefix("import ") {
            for part in rest.split(',') {
                let part = part.trim();
                let (module, alias) = match part.split_once(" as ") {
                    Some((m, a)) => (m.trim(), Some(a.trim())),
                    None => (part, None),
                };
                if python_matches_module(cand, target_file, module) {
                    b.reachable = true;
                    let qual = alias.unwrap_or_else(|| module.rsplit('.').next().unwrap_or(module));
                    b.module_aliases.insert(qual.to_string());
                }
            }
        }
    }
    b
}

fn js_matches_specifier(cand: &str, target_file: &str, spec: &str) -> bool {
    if extract::matches_relative_import(cand, target_file, spec) {
        return true;
    }
    if spec.starts_with('.') {
        let with_index = format!("{}/index", spec.trim_end_matches('/'));
        return extract::matches_relative_import(cand, target_file, &with_index);
    }
    // Non-relative workspace/alias path like `@/lib/math` or `src/lib/math`.
    let clean = spec
        .trim_start_matches("@/")
        .trim_start_matches("~/")
        .trim_end_matches('/');
    if clean.is_empty() {
        return false;
    }
    let norm = target_file.replace('\\', "/");
    let stem = norm
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(norm.as_str());
    stem == clean
        || stem.ends_with(&format!("/{clean}"))
        || stem == format!("{clean}/index")
        || stem.ends_with(&format!("/{clean}/index"))
}

fn first_quoted(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'\'' || b == b'"' {
            let tail = &s[idx + 1..];
            if let Some(end) = tail.find(b as char) {
                return Some(tail[..end].to_string());
            }
        }
    }
    None
}

fn js_ts_binding(cand: &str, text: &str, target_file: &str, bare: &str) -> PolyglotBinding {
    let mut b = PolyglotBinding::default();
    // Collapse multi-line import statements up to `;` or `from '...'` line.
    let mut stmts: Vec<String> = Vec::new();
    let mut acc = String::new();
    let mut in_import = false;
    for raw in text.lines() {
        let t = raw.trim();
        if t.starts_with("//") {
            continue;
        }
        if !in_import && (t.starts_with("import ") || t.contains("require(")) {
            if t.starts_with("import ") && !t.contains(" from ") && !t.ends_with(';') {
                in_import = true;
                acc = t.to_string();
                continue;
            }
            stmts.push(t.to_string());
        } else if in_import {
            acc.push(' ');
            acc.push_str(t);
            if t.contains(" from ") || t.ends_with(';') {
                stmts.push(std::mem::take(&mut acc));
                in_import = false;
            }
        }
    }
    if !acc.is_empty() {
        stmts.push(acc);
    }

    for stmt in stmts {
        let t = stmt.trim().trim_end_matches(';');
        if let Some(rest) = t.strip_prefix("import ") {
            if rest.starts_with("type ") {
                continue;
            }
            let Some((clause, after_from)) = rest.split_once(" from ") else {
                continue;
            };
            let Some(spec) = first_quoted(after_from) else {
                continue;
            };
            if !js_matches_specifier(cand, target_file, &spec) {
                continue;
            }
            let clause = clause.trim();
            if let Some(start) = clause.find('{') {
                if let Some(end) = clause[start..].find('}') {
                    for part in clause[start + 1..start + end].split(',') {
                        let p = part.trim().trim_start_matches("type ");
                        if p.is_empty() {
                            continue;
                        }
                        let (orig, alias) = match p.split_once(" as ") {
                            Some((o, a)) => (o.trim(), a.trim()),
                            None => (p, p),
                        };
                        if orig == bare {
                            b.reachable = true;
                            b.direct_names.insert(alias.to_string());
                        }
                    }
                }
            }
            let head = clause
                .split('{')
                .next()
                .unwrap_or("")
                .trim()
                .trim_end_matches(',');
            if let Some(ns) = head.strip_prefix("* as ") {
                b.reachable = true;
                b.module_aliases.insert(ns.trim().to_string());
            } else if !head.is_empty() {
                // Default import (can call default fn or `defaultObj.bare()`).
                b.reachable = true;
                b.direct_names.insert(head.to_string());
                b.module_aliases.insert(head.to_string());
            }
        } else if let Some(req_pos) = t.find("require(") {
            let Some(spec) = first_quoted(&t[req_pos + "require(".len()..]) else {
                continue;
            };
            if !js_matches_specifier(cand, target_file, &spec) {
                continue;
            }
            let lhs = t[..req_pos]
                .trim()
                .trim_end_matches('=')
                .trim()
                .trim_start_matches("const ")
                .trim_start_matches("let ")
                .trim_start_matches("var ")
                .trim();
            if let Some(inner) = lhs.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                for part in inner.split(',') {
                    let p = part.trim();
                    let (orig, alias) = match p.split_once(':') {
                        Some((o, a)) => (o.trim(), a.trim()),
                        None => (p, p),
                    };
                    if orig == bare {
                        b.reachable = true;
                        b.direct_names.insert(alias.to_string());
                    }
                }
            } else if !lhs.is_empty() {
                b.reachable = true;
                b.module_aliases.insert(lhs.to_string());
                if lhs == bare {
                    b.direct_names.insert(lhs.to_string());
                }
            }
        }
    }
    b
}

fn go_package_name(text: &str) -> Option<String> {
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("package ") {
            let pkg = rest.split_whitespace().next()?;
            if !pkg.is_empty() {
                return Some(pkg.to_string());
            }
        }
    }
    None
}

fn go_binding(
    cand: &str,
    cand_text: &str,
    target_file: &str,
    target_text: &str,
    bare: &str,
) -> PolyglotBinding {
    let mut b = PolyglotBinding::default();
    let cand_dir = dir_of(cand);
    let target_dir = dir_of(target_file);
    if cand_dir == target_dir {
        // Same Go package directory shares all symbols (exported and unexported).
        b.reachable = true;
        b.direct_names.insert(bare.to_string());
        return b;
    }
    // Cross-package Go calls require an exported (uppercase-initial) identifier.
    if !bare.chars().next().is_some_and(|c| c.is_ascii_uppercase()) || target_dir.is_empty() {
        return b;
    }
    let target_pkg = go_package_name(target_text).unwrap_or_else(|| {
        target_dir
            .rsplit('/')
            .next()
            .unwrap_or(target_dir)
            .to_string()
    });

    let mut in_block = false;
    for raw in cand_text.lines() {
        let t = raw.trim();
        if t.starts_with("//") {
            continue;
        }
        if t.starts_with("import (") || t == "import (" {
            in_block = true;
            continue;
        }
        if in_block && t.starts_with(')') {
            in_block = false;
            continue;
        }
        let spec_line = if in_block {
            Some(t)
        } else {
            t.strip_prefix("import ").map(str::trim)
        };
        let Some(line) = spec_line else { continue };
        let Some(q_start) = line.find('"') else {
            continue;
        };
        let after = &line[q_start + 1..];
        let Some(q_end) = after.find('"') else {
            continue;
        };
        let import_path = &after[..q_end];
        let alias_raw = line[..q_start].trim();
        if alias_raw == "_" {
            continue;
        }
        let matches = import_path == target_dir || import_path.ends_with(&format!("/{target_dir}"));
        if !matches {
            continue;
        }
        b.reachable = true;
        if alias_raw == "." {
            b.wildcard = true;
        } else if !alias_raw.is_empty() {
            b.module_aliases.insert(alias_raw.to_string());
        } else {
            b.module_aliases.insert(target_pkg.clone());
            if let Some(last) = import_path.rsplit('/').next() {
                b.module_aliases.insert(last.to_string());
            }
        }
    }
    b
}
