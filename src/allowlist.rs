//! Law G2 hardcoded signed hash-bound allowlist consumer (`.sigillum/allowlist.json`).
//!
//! First principles: any agent-writable or caller-overridable allowlist path turns a
//! fail-closed gate into a rubber stamp. This module reads strictly from the hardcoded
//! repository-relative path `.sigillum/allowlist.json` (+ `.sigillum/allowlist.json.sig`)
//! with ZERO CLI or environment path overrides:
//! - Missing file or `"entries": []` -> zero-entry fast path (no signature required).
//! - Non-empty `entries` -> MUST pass strict JSON schema validation (rejecting unknown
//!   fields such as self-asserted `"approvedBy"`), symlink/path-escape checks, detached
//!   OpenSSH signature verification under dedicated namespace `-n sigillum-allowlist`
//!   against `<os-home>/.config/sigillum/allowed_signers`, and live disk `sha256-c1`
//!   `lineSha256` verification on every entry.
//! - After a full-corpus gate run, every entry MUST have been matched at least once;
//!   unused/stale entries fail closed to force immediate cleanup.

use crate::allowlist_sig::{ensure_within_root, verify_detached_sig_with, verify_live_line_hash};
use crate::json::{self, Value};
use crate::os_trust;
use crate::velum::root::strip_verbatim_prefix;
use crate::velum::stamp::{Scheme, Stamp};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path};

/// Hardcoded repository-relative allowlist path (never overridable by CLI or env).
pub const ALLOWLIST_REL: &str = ".sigillum/allowlist.json";
/// Hardcoded repository-relative detached signature path.
pub const ALLOWLIST_SIG_REL: &str = ".sigillum/allowlist.json.sig";
/// Dedicated OpenSSH signing namespace preventing cross-context signature replay.
pub const ALLOWLIST_NAMESPACE: &str = "sigillum-allowlist";

/// One verified allowlist exemption record bound to a live file line hash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllowlistEntry {
    pub id: String,
    pub rule_id: String,
    pub path: String,
    pub symbol: Option<String>,
    pub line: usize,
    pub line_sha256: String,
    pub reason: String,
}

/// Verification status of the repository's `.sigillum/allowlist.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AllowlistState {
    /// File absent or `entries: []` — zero exemptions granted, no signature needed.
    ZeroEntries,
    /// Non-empty entries cryptographically verified and matching live disk `lineSha256`.
    Verified {
        principal: String,
        entries: Vec<AllowlistEntry>,
    },
}

impl AllowlistState {
    pub fn status_label(&self) -> &'static str {
        match self {
            Self::ZeroEntries => "zero_entries",
            Self::Verified { .. } => "verified",
        }
    }

    pub fn entries(&self) -> &[AllowlistEntry] {
        match self {
            Self::ZeroEntries => &[],
            Self::Verified { entries, .. } => entries,
        }
    }

    /// Match `(rule_id, rel_path, line)` against verified entries and record `id` in `matched`.
    pub fn match_entry(
        &self,
        rule_id: &str,
        rel_path: &str,
        line: usize,
        matched: &mut BTreeSet<String>,
    ) -> bool {
        let norm = rel_path.replace('\\', "/");
        for entry in self.entries() {
            if entry.line == line
                && entry.path == norm
                && (entry.rule_id == rule_id || entry.rule_id == "*")
            {
                matched.insert(entry.id.clone());
                return true;
            }
        }
        false
    }

    /// Return IDs of all entries that were never matched during a full-corpus run.
    pub fn unused_ids(&self, matched: &BTreeSet<String>) -> Vec<String> {
        self.entries()
            .iter()
            .filter(|e| !matched.contains(&e.id))
            .map(|e| e.id.clone())
            .collect()
    }
}

/// Failure loading or verifying `.sigillum/allowlist.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllowlistError {
    pub code: &'static str,
    pub message: String,
}

impl AllowlistError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// Load and strictly verify `<repo_root>/.sigillum/allowlist.json` (+ `.sig`).
pub fn load_and_verify(repo_root: &Path) -> Result<AllowlistState, AllowlistError> {
    load_and_verify_with(repo_root, None)
}

/// Library-only loader accepting an explicit test `signers_override` (CLI/MCP always pass `None`).
pub fn load_and_verify_with(
    repo_root: &Path,
    signers_override: Option<&Path>,
) -> Result<AllowlistState, AllowlistError> {
    let canon_root = fs::canonicalize(repo_root)
        .map(|p| strip_verbatim_prefix(&p))
        .unwrap_or_else(|_| strip_verbatim_prefix(repo_root));
    let sig_dir = canon_root.join(".sigillum");
    if let Ok(dm) = fs::symlink_metadata(&sig_dir) {
        if os_trust::is_symlink_or_reparse(&dm) {
            return Err(AllowlistError::new(
                "allowlist_symlink",
                ".sigillum must not be a symlink or reparse point",
            ));
        }
    }
    let path = canon_root.join(ALLOWLIST_REL);
    let meta = match fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(AllowlistState::ZeroEntries);
        }
        Err(e) => {
            return Err(AllowlistError::new(
                "allowlist_unreadable",
                format!("cannot stat {ALLOWLIST_REL}: {e}"),
            ));
        }
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(AllowlistError::new(
            "allowlist_symlink",
            format!("{ALLOWLIST_REL} must be a regular file, not a symlink"),
        ));
    }
    ensure_within_root(&path, &canon_root, ALLOWLIST_REL)?;
    let raw = fs::read(&path).map_err(|e| {
        AllowlistError::new(
            "allowlist_unreadable",
            format!("cannot read {ALLOWLIST_REL}: {e}"),
        )
    })?;
    let text = std::str::from_utf8(&raw).map_err(|_| {
        AllowlistError::new(
            "allowlist_invalid_utf8",
            format!("{ALLOWLIST_REL} is not valid UTF-8"),
        )
    })?;
    let doc = json::parse(text).map_err(|e| {
        AllowlistError::new(
            "allowlist_invalid_json",
            format!("{ALLOWLIST_REL} invalid JSON: {e}"),
        )
    })?;
    let entries = parse_strict_allowlist(&doc)?;
    if entries.is_empty() {
        return Ok(AllowlistState::ZeroEntries);
    }

    let sig_path = canon_root.join(ALLOWLIST_SIG_REL);
    let sig_meta = fs::symlink_metadata(&sig_path).map_err(|_| {
        AllowlistError::new(
            "sig_missing",
            format!(
                "{ALLOWLIST_REL} has {} non-empty entries but {ALLOWLIST_SIG_REL} is missing",
                entries.len()
            ),
        )
    })?;
    if sig_meta.file_type().is_symlink() || !sig_meta.is_file() {
        return Err(AllowlistError::new(
            "sig_symlink",
            format!("{ALLOWLIST_SIG_REL} must be a regular file, not a symlink"),
        ));
    }
    ensure_within_root(&sig_path, &canon_root, ALLOWLIST_SIG_REL)?;

    let principal = verify_detached_sig_with(&raw, &sig_path, signers_override)?;
    for entry in &entries {
        verify_live_line_hash(&canon_root, entry)?;
    }

    Ok(AllowlistState::Verified { principal, entries })
}

fn parse_strict_allowlist(doc: &Value) -> Result<Vec<AllowlistEntry>, AllowlistError> {
    let pairs = doc.as_object().ok_or_else(|| {
        AllowlistError::new("allowlist_schema", "allowlist root must be a JSON object")
    })?;
    let mut version: Option<i64> = None;
    let mut entries_val: Option<&[Value]> = None;
    for (k, v) in pairs {
        match k.as_str() {
            "schema_version" => version = v.as_i64(),
            "entries" => entries_val = v.as_array(),
            other => {
                return Err(AllowlistError::new(
                    "allowlist_unknown_field",
                    format!(
                        "unknown top-level allowlist field '{other}' rejected (fail-closed schema)"
                    ),
                ));
            }
        }
    }
    if version != Some(1) {
        return Err(AllowlistError::new(
            "allowlist_schema",
            "allowlist schema_version must be 1",
        ));
    }
    let arr = entries_val.ok_or_else(|| {
        AllowlistError::new("allowlist_schema", "allowlist missing 'entries' array")
    })?;
    let mut out = Vec::with_capacity(arr.len());
    let mut seen_ids = BTreeSet::new();
    for (idx, item) in arr.iter().enumerate() {
        let entry = parse_strict_entry(item, idx)?;
        if !seen_ids.insert(entry.id.clone()) {
            return Err(AllowlistError::new(
                "allowlist_duplicate_id",
                format!("duplicate allowlist entry id '{}'", entry.id),
            ));
        }
        out.push(entry);
    }
    Ok(out)
}

fn parse_strict_entry(item: &Value, idx: usize) -> Result<AllowlistEntry, AllowlistError> {
    let pairs = item.as_object().ok_or_else(|| {
        AllowlistError::new(
            "allowlist_schema",
            format!("entries[{idx}] must be a JSON object"),
        )
    })?;
    let (mut id, mut rule_id, mut path, mut symbol, mut line, mut line_sha256, mut reason) =
        (None, None, None, None, None, None, None);
    for (k, v) in pairs {
        match k.as_str() {
            "id" => id = v.as_str().map(str::to_string),
            "ruleId" => rule_id = v.as_str().map(str::to_string),
            "path" => path = v.as_str().map(str::to_string),
            "symbol" => symbol = v.as_str().map(str::to_string),
            "line" => line = v.as_i64(),
            "lineSha256" => line_sha256 = v.as_str().map(str::to_string),
            "reason" => reason = v.as_str().map(str::to_string),
            other => {
                return Err(AllowlistError::new(
                    "allowlist_unknown_field",
                    format!(
                        "entries[{idx}] contains disallowed field '{other}' (self-asserted fields rejected)"
                    ),
                ));
            }
        }
    }
    let need_str = |opt: Option<String>, name: &str| -> Result<String, AllowlistError> {
        let s = opt.unwrap_or_default();
        if s.trim().is_empty() {
            return Err(AllowlistError::new(
                "allowlist_schema",
                format!("entries[{idx}] missing non-empty '{name}'"),
            ));
        }
        Ok(s)
    };
    let line_num = match line {
        Some(n) if n >= 1 => n as usize,
        _ => {
            return Err(AllowlistError::new(
                "allowlist_schema",
                format!("entries[{idx}] 'line' must be a positive integer"),
            ));
        }
    };
    let raw_path = need_str(path, "path")?;
    let clean_path = validate_safe_rel(&raw_path)?;
    let sha = need_str(line_sha256, "lineSha256")?;
    let parsed_stamp = Stamp::parse(&sha).map_err(|e| {
        AllowlistError::new(
            "allowlist_bad_hash",
            format!("entries[{idx}] invalid lineSha256: {e}"),
        )
    })?;
    if parsed_stamp.scheme != Scheme::C1 {
        return Err(AllowlistError::new(
            "allowlist_bad_hash",
            format!("entries[{idx}] lineSha256 must use sha256-c1 scheme"),
        ));
    }
    Ok(AllowlistEntry {
        id: need_str(id, "id")?,
        rule_id: need_str(rule_id, "ruleId")?,
        path: clean_path,
        symbol,
        line: line_num,
        line_sha256: sha,
        reason: need_str(reason, "reason")?,
    })
}

fn validate_safe_rel(raw: &str) -> Result<String, AllowlistError> {
    if raw.contains('\0') || raw.contains(':') || raw.starts_with('/') || raw.starts_with('\\') {
        return Err(AllowlistError::new(
            "allowlist_unsafe_path",
            format!("allowlist path '{raw}' must be a safe repository-relative path"),
        ));
    }
    let norm = raw.replace('\\', "/");
    let mut parts = Vec::new();
    for seg in norm.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(AllowlistError::new(
                "allowlist_unsafe_path",
                format!("allowlist path '{raw}' must not traverse with '..'"),
            ));
        }
        let mut comps = Path::new(seg).components();
        match (comps.next(), comps.next()) {
            (Some(Component::Normal(_)), None) => parts.push(seg),
            _ => {
                return Err(AllowlistError::new(
                    "allowlist_unsafe_path",
                    format!("allowlist path '{raw}' has invalid component"),
                ));
            }
        }
    }
    if parts.is_empty() {
        return Err(AllowlistError::new(
            "allowlist_unsafe_path",
            "allowlist path is empty",
        ));
    }
    Ok(parts.join("/"))
}
