//! Link 1/2/3 verification helpers for Law G5 `chisel verify-citation`.
//!
//! Separated from `citation.rs` to keep each module focused and `<500` executable LOC.
//! Verifies:
//! 1. Executable non-skipped test AST node (`find_matching_unit`, `is_executable_test_unit`,
//!    `test_unit_is_skipped`).
//! 2. Direct, 1-hop helper, or Chisel-graph call edge to the target production symbol
//!    evaluated on comment-and-string-stripped code (`check_call_edge`).
//! 3. Passing live test receipt (`executed_count >= 1`, zero failures, matching `git_tree`
//!    when present) from an explicit receipt file or Chisel store (`check_live_receipt`).

pub use crate::citation::{find_matching_unit, is_executable_test_unit, CitationSpec};
use crate::engine::{normalize_test_id, Engine};
use crate::extract::{self, CodeUnit};
use crate::json;
use crate::suppress::{self, Kind};
use crate::syntax::{strip_source, StripMode};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// Walk backwards from `line_start` (1-indexed) through all contiguous preceding
/// attributes, decorators, doc-comments, comments, and blank lines so arbitrarily
/// separated `#[ignore]` / `@pytest.mark.skip` / `@Disabled` markers are always caught.
fn preceding_attr_start(test_file: &str, source: &str, line_start: usize) -> usize {
    let lines: Vec<&str> = source.lines().collect();
    if line_start <= 1 || lines.is_empty() {
        return 1;
    }
    let stripped = strip_source(test_file, source, StripMode::CodeOnly);
    let code_lines: Vec<&str> = stripped.kept.lines().collect();
    let mut idx = (line_start - 1).min(lines.len());
    let mut attr_start = line_start;
    let mut in_block_comment = false;
    let mut bracket_depth = 0usize;
    let mut paren_depth = 0usize;
    while idx > 0 {
        idx -= 1;
        let t = lines[idx].trim();
        let c = code_lines.get(idx).copied().unwrap_or(t);
        if t.is_empty() {
            attr_start = idx + 1;
            continue;
        }
        if in_block_comment {
            attr_start = idx + 1;
            if t.contains("/*") {
                in_block_comment = false;
            }
            continue;
        }
        if t.ends_with("*/") && !t.contains("/*") {
            in_block_comment = true;
            attr_start = idx + 1;
            continue;
        }
        let update_depths = |s: &str, bd: &mut usize, pd: &mut usize| {
            for b in s.bytes().rev() {
                match b {
                    b']' => *bd += 1,
                    b'[' => *bd = bd.saturating_sub(1),
                    b')' => *pd += 1,
                    b'(' => *pd = pd.saturating_sub(1),
                    _ => {}
                }
            }
        };
        if bracket_depth > 0 || paren_depth > 0 {
            update_depths(c, &mut bracket_depth, &mut paren_depth);
            attr_start = idx + 1;
            continue;
        }
        let is_attr_or_comment = t.starts_with("#[")
            || t.starts_with("#![")
            || t.starts_with('@')
            || t.starts_with("//")
            || t.starts_with("/*")
            || t.starts_with('*')
            || t.starts_with('#')
            || t.ends_with(']')
            || t.ends_with(')')
            || t.ends_with(',')
            || t.ends_with("!(");
        let looks_like_prev_item = t.ends_with('}')
            || t.ends_with(';')
            || t.starts_with("fn ")
            || t.starts_with("pub fn ")
            || t.starts_with("async fn ")
            || t.starts_with("def ")
            || t.starts_with("async def ")
            || t.starts_with("func ")
            || t.starts_with("function ")
            || t.starts_with("class ")
            || t.starts_with("struct ")
            || t.starts_with("enum ")
            || t.starts_with("impl ")
            || t.starts_with("mod ")
            || t.starts_with("use ")
            || t.starts_with("import ");
        if is_attr_or_comment && !looks_like_prev_item {
            update_depths(c, &mut bracket_depth, &mut paren_depth);
            attr_start = idx + 1;
            continue;
        }
        break;
    }
    attr_start
}

pub fn test_unit_is_skipped(test_file: &str, source: &str, unit: &CodeUnit) -> bool {
    let scan = suppress::scan_diff(
        &BTreeMap::new(),
        &[(test_file.to_string(), source.to_string())],
        &|_| None,
    );
    let attr_start = preceding_attr_start(test_file, source, unit.line_start);
    if scan
        .suppressions
        .iter()
        .any(|f| f.kind == Kind::TestSkip && f.line >= attr_start && f.line <= unit.line_end)
    {
        return true;
    }
    if test_file.to_ascii_lowercase().ends_with(".rs") {
        // Crate-level `#![cfg(any())]` / `#![cfg(false)]` disables all tests in the file.
        if scan.suppressions.iter().any(|f| {
            f.kind == Kind::TestSkip && f.line <= unit.line_start && f.text.contains("#![")
        }) {
            return true;
        }
        // Always-false `#[cfg(...)]` on any enclosing `mod { ... }` disables this test.
        for mod_line in suppress::enclosing_rust_mod_lines(source, unit.line_start) {
            let mod_attr_start = preceding_attr_start(test_file, source, mod_line);
            if scan
                .suppressions
                .iter()
                .any(|f| f.kind == Kind::TestSkip && f.line >= mod_attr_start && f.line <= mod_line)
            {
                return true;
            }
        }
    }
    false
}

fn body_calls_symbol(file: &str, body: &str, target_symbol: &str, require_qualified: bool) -> bool {
    let bare = target_symbol
        .rsplit([':', '.'])
        .next()
        .unwrap_or(target_symbol);
    let stripped = strip_source(file, body, StripMode::CodeOnly);
    if !require_qualified {
        let sites = extract::calls::call_sites_scoped(&stripped.kept);
        if sites.contains_key(bare) || sites.contains_key(target_symbol) {
            return true;
        }
    }
    let bytes = stripped.kept.as_bytes();
    let needle = bare.as_bytes();
    if needle.is_empty() || bytes.len() < needle.len() + 1 {
        return false;
    }
    let is_id = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    for i in 0..=bytes.len() - needle.len() {
        if &bytes[i..i + needle.len()] != needle {
            continue;
        }
        if i > 0 && is_id(bytes[i - 1]) {
            continue;
        }
        if require_qualified {
            let before = stripped.kept[..i].trim_end();
            let qual_prefix = before
                .strip_suffix("::")
                .or_else(|| before.strip_suffix('.'));
            let Some(qual) = qual_prefix else {
                continue;
            };
            let qual_ident: String = qual
                .chars()
                .rev()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            if qual_ident.is_empty() || qual_ident == "self" {
                continue;
            }
        }
        let mut j = i + needle.len();
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if j + 2 < bytes.len() && &bytes[j..j + 3] == b"::<" {
            let mut depth = 0usize;
            j += 2;
            while j < bytes.len() {
                if bytes[j] == b'<' {
                    depth += 1;
                } else if bytes[j] == b'>' {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        j += 1;
                        break;
                    }
                }
                j += 1;
            }
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
        }
        if bytes.get(j) == Some(&b'(') {
            return true;
        }
    }
    false
}

fn slice_lines(text: &str, start_1: usize, end_1: usize) -> String {
    text.lines()
        .skip(start_1.saturating_sub(1))
        .take(end_1.saturating_sub(start_1).saturating_add(1))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Check Link 2: test directly calls `target_symbol` (or calls a local helper / transitive
/// chain recorded in Chisel's graph that invokes `target_symbol`).
pub fn check_call_edge(
    repo_root: &Path,
    spec: &CitationSpec,
    test_text: &str,
    test_unit: &CodeUnit,
    test_units: &[CodeUnit],
    engine_opt: Option<&Engine>,
) -> bool {
    let Ok(target_abs) =
        crate::allowlist_sig::resolve_contained_read(repo_root, &spec.target_file, "target_file")
    else {
        return false;
    };
    let Ok(target_text) = fs::read_to_string(&target_abs) else {
        return false;
    };
    let target_units = extract::extract_code_units_in(&spec.target_file, &target_text, None, false);
    if find_matching_unit(&target_units, &spec.target_symbol).is_none() {
        return false;
    }

    // If the test file defines its own local symbol with the same bare name as the target
    // production symbol (different file), unqualified calls hit the local dummy instead of
    // the production target: require a module/crate-qualified call and never treat the local
    // dummy itself as a bridging helper.
    let bare_target = spec
        .target_symbol
        .rsplit([':', '.'])
        .next()
        .unwrap_or(&spec.target_symbol);
    let has_local_shadow = spec.test_file != spec.target_file
        && test_units.iter().any(|u| {
            u.name == bare_target
                || u.name.ends_with(&format!("::{bare_target}"))
                || u.name.ends_with(&format!(".{bare_target}"))
        });

    let test_body = slice_lines(test_text, test_unit.line_start, test_unit.line_end);
    if body_calls_symbol(
        &spec.test_file,
        &test_body,
        &spec.target_symbol,
        has_local_shadow,
    ) {
        return true;
    }

    for helper in test_units {
        if helper.name == test_unit.name
            || is_executable_test_unit(&spec.test_file, helper)
            || (has_local_shadow
                && (helper.name == bare_target
                    || helper.name.ends_with(&format!("::{bare_target}"))
                    || helper.name.ends_with(&format!(".{bare_target}"))))
        {
            continue;
        }
        if body_calls_symbol(&spec.test_file, &test_body, &helper.name, false) {
            let helper_body = slice_lines(test_text, helper.line_start, helper.line_end);
            if body_calls_symbol(
                &spec.test_file,
                &helper_body,
                &spec.target_symbol,
                has_local_shadow,
            ) {
                return true;
            }
        }
    }

    if let Some(engine) = engine_opt {
        let bare_test = spec
            .test_symbol
            .rsplit([':', '.'])
            .next()
            .unwrap_or(&spec.test_symbol);
        let bare_target = spec
            .target_symbol
            .rsplit([':', '.'])
            .next()
            .unwrap_or(&spec.target_symbol);
        let test_ids: Vec<String> = engine
            .store
            .rows("test_units")
            .iter()
            .filter(|u| {
                u.get("file_path").and_then(|v| v.as_str()) == Some(spec.test_file.as_str())
                    && u.get("name").and_then(|v| v.as_str()).is_some_and(|n| {
                        n == spec.test_symbol
                            || n == bare_test
                            || n.ends_with(&format!(".{bare_test}"))
                    })
            })
            .filter_map(|u| u.get("id").and_then(|v| v.as_str()).map(str::to_string))
            .collect();
        let target_ids: Vec<String> = engine
            .store
            .rows("code_units")
            .iter()
            .filter(|u| {
                u.get("file_path").and_then(|v| v.as_str()) == Some(spec.target_file.as_str())
                    && u.get("name")
                        .and_then(|v| v.as_str())
                        .is_some_and(|n| n == spec.target_symbol || n == bare_target)
            })
            .filter_map(|u| u.get("id").and_then(|v| v.as_str()).map(str::to_string))
            .collect();
        for tid in &test_ids {
            for edge in engine.store.rows("test_edges") {
                if edge.get("test_id").and_then(|v| v.as_str()) == Some(tid.as_str())
                    && edge
                        .get("code_id")
                        .and_then(|v| v.as_str())
                        .is_some_and(|cid| target_ids.iter().any(|t| t == cid))
                {
                    return true;
                }
            }
        }
    }

    false
}

/// Check Link 3: live passing execution count from explicit receipt file or Chisel store.
pub fn check_live_receipt(
    repo_root: &Path,
    spec: &CitationSpec,
    receipt_path: Option<&Path>,
    current_tree: Option<&str>,
    engine_opt: Option<&Engine>,
) -> u64 {
    let bare = spec
        .test_symbol
        .rsplit([':', '.'])
        .next()
        .unwrap_or(&spec.test_symbol);
    let norm_colon = normalize_test_id(&format!("{}::{}", spec.test_file, spec.test_symbol));
    let matches_id = |id: &str| {
        let n = normalize_test_id(id);
        n == norm_colon
            || n == spec.test_symbol
            || n == bare
            || n.ends_with(&format!(":{bare}"))
            || n.ends_with(&format!(".{bare}"))
    };

    if let Some(path) = receipt_path {
        let raw_path = path.to_string_lossy();
        let Ok(full) =
            crate::allowlist_sig::resolve_contained_read(repo_root, &raw_path, "receipt")
        else {
            return 0;
        };
        let Ok(raw) = fs::read_to_string(&full) else {
            return 0;
        };
        let Ok(doc) = json::parse(&raw) else {
            return 0;
        };
        if let Some(want_tree) = current_tree {
            let rec_tree = doc
                .get("git_tree")
                .or_else(|| doc.get("tree"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if rec_tree.is_empty() || rec_tree != want_tree {
                return 0;
            }
        }
        if doc.get("passed").and_then(|v| v.as_bool()) == Some(false) {
            return 0;
        }
        if doc.get("failed").and_then(|v| v.as_i64()).unwrap_or(0) > 0 {
            return 0;
        }
        if let Some(skipped_names) = doc.get("skipped_tests").and_then(|v| v.as_array()) {
            if skipped_names
                .iter()
                .filter_map(|v| v.as_str())
                .any(matches_id)
            {
                return 0;
            }
        }
        if let Some(rows) = doc
            .get("tests")
            .or_else(|| doc.get("results"))
            .and_then(|v| v.as_array())
        {
            let mut count = 0u64;
            for row in rows {
                let id = row
                    .get("test_id")
                    .or_else(|| row.get("name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let passed = row
                    .get("passed")
                    .and_then(|v| v.as_bool())
                    .unwrap_or_else(|| {
                        row.get("status").and_then(|v| v.as_str()) == Some("passed")
                    });
                if matches_id(id) && passed {
                    count += 1;
                }
            }
            return count;
        }
        if let Some(n) = doc
            .get("executed_count")
            .or_else(|| doc.get("executed"))
            .and_then(|v| v.as_i64())
        {
            // Aggregate receipts without per-test rows MUST explicitly confirm `passed: true`,
            // bind the cited test ID/citation, and match `current_tree` when inside a git repo.
            let passed = doc.get("passed").and_then(|v| v.as_bool()) == Some(true);
            let skipped = doc.get("skipped").and_then(|v| v.as_i64()).unwrap_or(0);
            let binds_test = doc
                .get("test_id")
                .or_else(|| doc.get("test_name"))
                .or_else(|| doc.get("name"))
                .and_then(|v| v.as_str())
                .is_some_and(matches_id);
            let tree_ok = match current_tree {
                None => true,
                Some(want) => doc
                    .get("git_tree")
                    .or_else(|| doc.get("tree"))
                    .and_then(|v| v.as_str())
                    .is_some_and(|t| !t.is_empty() && t == want),
            };
            if passed && binds_test && tree_ok && skipped == 0 && n > 0 {
                return n as u64;
            }
        }
        return 0;
    }

    let Some(engine) = engine_opt else {
        return 0;
    };
    let mut executed_passes = 0u64;
    let mut latest_passed: Option<bool> = None;
    for row in engine.store.rows("test_results") {
        let Some(id) = row.get("test_id").and_then(|v| v.as_str()) else {
            continue;
        };
        if !matches_id(id) {
            continue;
        }
        if let (Some(want_tree), Some(row_tree)) =
            (current_tree, row.get("tree").and_then(|v| v.as_str()))
        {
            if row_tree != want_tree {
                continue;
            }
        }
        let passed = row.get("passed").and_then(|v| v.as_bool()).unwrap_or(false);
        latest_passed = Some(passed);
        if passed {
            executed_passes += 1;
        }
    }
    // Latest recorded outcome in `test_results` is authoritative: a recorded failure MUST
    // fail closed (0) and NEVER fall through to stale `test_passes`.
    if let Some(passed) = latest_passed {
        return if passed { executed_passes } else { 0 };
    }
    if let Some(passes) = engine
        .store
        .doc
        .get("test_passes")
        .and_then(|v| v.as_object())
    {
        for (k, entry) in passes {
            if !matches_id(k) {
                continue;
            }
            if let (Some(want_tree), Some(tree)) =
                (current_tree, entry.get("tree").and_then(|v| v.as_str()))
            {
                if tree != want_tree {
                    continue;
                }
            }
            return 1;
        }
    }
    0
}
