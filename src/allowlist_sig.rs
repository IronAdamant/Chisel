//! OpenSSH signature and live `sha256-c1` disk-line verification for `.sigillum/allowlist.json`.
//!
//! Separated from `allowlist.rs` to keep each module focused and `<500` executable LOC.
//! Verifies detached OpenSSH signatures strictly under `-n sigillum-allowlist` against
//! `<os-home>/.config/sigillum/allowed_signers` (never from the agent workspace) and checks
//! every entry's `lineSha256` against live disk content with symlink/path-escape guards.

use crate::allowlist::{AllowlistEntry, AllowlistError, ALLOWLIST_NAMESPACE};
use crate::os_trust;
use crate::velum::root::{has_ntfs_ads, normalize_separators, strip_verbatim_prefix};
use crate::velum::stamp::{self, Scheme, Stamp};
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;

/// Verify that no existing path segment from `anchor` down to `target` is a symlink or
/// Windows NTFS reparse point / directory junction.
pub(crate) fn reject_reparse_below(
    anchor: &Path,
    target: &Path,
    label: &str,
) -> Result<(), String> {
    let anchor_norm = normalize_separators(anchor)
        .trim_end_matches('/')
        .to_string();
    let target_norm = normalize_separators(target);
    let rel_str = if cfg!(windows) {
        let al = anchor_norm.to_ascii_lowercase();
        let tl = target_norm.to_ascii_lowercase();
        if tl == al {
            ""
        } else if tl.starts_with(&format!("{al}/")) {
            &target_norm[anchor_norm.len() + 1..]
        } else {
            return Err(format!(
                "{label}: path escapes anchor '{}'",
                anchor.display()
            ));
        }
    } else if target_norm == anchor_norm {
        ""
    } else if let Some(r) = target_norm.strip_prefix(&format!("{anchor_norm}/")) {
        r
    } else {
        return Err(format!(
            "{label}: path escapes anchor '{}'",
            anchor.display()
        ));
    };
    let mut cur = anchor.to_path_buf();
    for seg in rel_str.split('/').filter(|s| !s.is_empty()) {
        cur.push(seg);
        if let Ok(meta) = fs::symlink_metadata(&cur) {
            if os_trust::is_symlink_or_reparse(&meta) {
                return Err(format!(
                    "{label}: symlink or reparse point refused at '{}'",
                    cur.display()
                ));
            }
        }
    }
    Ok(())
}

/// Refuse symlinks and Windows NTFS junctions/reparse points on a storage directory
/// (`Store::open`, `ready`, external `CHISEL_STORAGE_DIR`) and its existing ancestors
/// and core snapshot files.
pub fn reject_reparse_storage_dir(dir: &Path) -> Result<(), String> {
    let abs = if dir.is_absolute() {
        strip_verbatim_prefix(dir)
    } else {
        let cwd = std::env::current_dir()
            .and_then(fs::canonicalize)
            .map(|c| strip_verbatim_prefix(&c))
            .unwrap_or_else(|_| PathBuf::from("."));
        cwd.join(dir)
    };
    let mut cur = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::Prefix(_) | Component::RootDir => cur.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(format!(
                    "storage directory must not contain '..': '{}'",
                    dir.display()
                ));
            }
            Component::Normal(seg) => {
                cur.push(seg);
                #[cfg(target_os = "macos")]
                if matches!(cur.to_str(), Some("/var" | "/tmp" | "/etc")) {
                    continue;
                }
                if let Ok(meta) = fs::symlink_metadata(&cur) {
                    if os_trust::is_symlink_or_reparse(&meta) {
                        return Err(format!(
                            "storage directory '{}' traverses symlink or reparse point at '{}'",
                            dir.display(),
                            cur.display()
                        ));
                    }
                }
            }
        }
    }
    if let Ok(meta) = fs::symlink_metadata(&abs) {
        if os_trust::is_symlink_or_reparse(&meta) || !meta.is_dir() {
            return Err(format!(
                "storage directory '{}' is a symlink, reparse point, or non-directory",
                dir.display()
            ));
        }
        for name in ["store", "store.tmp", "counts.json", "chisel.lock"] {
            let child = abs.join(name);
            if let Ok(cmeta) = fs::symlink_metadata(&child) {
                if os_trust::is_symlink_or_reparse(&cmeta) {
                    return Err(format!(
                        "storage file '{}' is a symlink or reparse point",
                        child.display()
                    ));
                }
            }
        }
    }
    Ok(())
}

/// If `candidate` is an absolute path whose ancestor prefix canonicalizes to `canon_base`
/// (e.g. Windows 8.3 short paths like `RUNNER~1` or macOS `/var` -> `/private/var`),
/// rebase the remaining tail onto `canon_base` so `reject_reparse_below` still inspects
/// every path segment inside `canon_base`.
fn rebase_abs_to_canon_base(candidate: &Path, canon_base: &Path) -> PathBuf {
    if path_starts_with_ci(candidate, canon_base) || !candidate.is_absolute() {
        return candidate.to_path_buf();
    }
    let mut prefix = PathBuf::new();
    for comp in candidate.components() {
        prefix.push(comp);
        if matches!(comp, Component::Prefix(_)) {
            continue;
        }
        if let Ok(canon) = fs::canonicalize(&prefix) {
            let clean = strip_verbatim_prefix(&canon);
            if path_starts_with_ci(&clean, canon_base) && path_starts_with_ci(canon_base, &clean) {
                if let Ok(tail) = candidate.strip_prefix(&prefix) {
                    return canon_base.join(tail);
                }
            }
        }
    }
    candidate.to_path_buf()
}

/// Resolve a caller-supplied read path strictly inside `repo_root`, rejecting empty/NUL/ADS,
/// `..` traversal, symlinks/reparse points on any ancestor or leaf, and outside-repo paths.
pub fn resolve_contained_read(repo_root: &Path, raw: &str, label: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(format!("{label}: empty or invalid path"));
    }
    let p = Path::new(trimmed);
    if has_ntfs_ads(p) {
        return Err(format!(
            "{label}: NTFS alternate data stream path refused ({trimmed})"
        ));
    }
    for comp in p.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(format!(
                "{label}: path traversal '..' outside repository root is refused ({trimmed})"
            ));
        }
    }
    let canon_root = fs::canonicalize(repo_root)
        .map(|c| strip_verbatim_prefix(&c))
        .unwrap_or_else(|_| strip_verbatim_prefix(repo_root));
    let candidate = if p.is_absolute() {
        rebase_abs_to_canon_base(&strip_verbatim_prefix(p), &canon_root)
    } else {
        if trimmed.contains(':') {
            return Err(format!("{label}: colon/ADS path refused ({trimmed})"));
        }
        canon_root.join(p)
    };
    if !path_starts_with_ci(&candidate, &canon_root) {
        return Err(format!("{label}: path escapes repository root ({trimmed})"));
    }
    reject_reparse_below(&canon_root, &candidate, label)?;
    let meta = fs::symlink_metadata(&candidate)
        .map_err(|e| format!("{label}: cannot read '{trimmed}': {e}"))?;
    if os_trust::is_symlink_or_reparse(&meta) || !meta.is_file() {
        return Err(format!(
            "{label}: symlink or non-regular file refused ({trimmed})"
        ));
    }
    ensure_within_root(&candidate, &canon_root, label).map_err(|e| e.message)?;
    fs::canonicalize(&candidate)
        .map(|c| strip_verbatim_prefix(&c))
        .map_err(|e| format!("{label}: cannot canonicalize '{trimmed}': {e}"))
}

/// Resolve a caller-supplied `write_receipt` destination strictly inside `storage_dir`
/// (or `<repo_root>/.chisel`), refusing `..`, symlinks, NTFS junctions/reparse points on
/// `.chisel` or any ancestor/leaf, and arbitrary external paths.
pub fn resolve_contained_receipt_write(
    repo_root: &Path,
    storage_dir: Option<&Path>,
    raw: &str,
) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err("write_receipt: empty or invalid path".into());
    }
    let p = Path::new(trimmed);
    if has_ntfs_ads(p) {
        return Err(format!(
            "write_receipt: NTFS alternate data stream path refused ({trimmed})"
        ));
    }
    for comp in p.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(format!(
                "write_receipt: path traversal '..' refused ({trimmed})"
            ));
        }
    }
    let canon_root = fs::canonicalize(repo_root)
        .map(|c| strip_verbatim_prefix(&c))
        .unwrap_or_else(|_| strip_verbatim_prefix(repo_root));
    let default_store = canon_root.join(".chisel");
    // Check `.chisel` BEFORE any canonicalization so an NTFS junction `.chisel -> outside`
    // is rejected immediately instead of normalizing `base` to `<outside>`.
    reject_reparse_below(&canon_root, &default_store, "write_receipt")?;
    if default_store.exists() {
        let canon_def = fs::canonicalize(&default_store)
            .map(|c| strip_verbatim_prefix(&c))
            .map_err(|e| format!("write_receipt: cannot canonicalize .chisel: {e}"))?;
        if !path_starts_with_ci(&canon_def, &canon_root) {
            return Err("write_receipt: .chisel escapes repository root".into());
        }
    }

    let base = match storage_dir {
        Some(sd) => {
            let raw_sd = strip_verbatim_prefix(sd);
            if path_starts_with_ci(&raw_sd, &canon_root) {
                reject_reparse_below(&canon_root, &raw_sd, "write_receipt")?;
            } else {
                reject_reparse_storage_dir(&raw_sd).map_err(|e| format!("write_receipt: {e}"))?;
            }
            if raw_sd.exists() {
                let canon_sd = fs::canonicalize(&raw_sd)
                    .map(|c| strip_verbatim_prefix(&c))
                    .map_err(|e| format!("write_receipt: cannot canonicalize storage_dir: {e}"))?;
                if path_starts_with_ci(&raw_sd, &canon_root)
                    && !path_starts_with_ci(&canon_sd, &canon_root)
                {
                    return Err("write_receipt: storage_dir escapes repository root".into());
                }
                canon_sd
            } else {
                raw_sd
            }
        }
        None => default_store.clone(),
    };

    let candidate = if p.is_absolute() {
        let stripped = strip_verbatim_prefix(p);
        let rebased = rebase_abs_to_canon_base(&stripped, &base);
        if path_starts_with_ci(&rebased, &base) {
            rebased
        } else {
            rebase_abs_to_canon_base(&stripped, &default_store)
        }
    } else {
        if trimmed.contains(':') {
            return Err(format!("write_receipt: colon/ADS path refused ({trimmed})"));
        }
        let norm = trimmed.replace('\\', "/");
        if norm.starts_with(".chisel/") {
            canon_root.join(p)
        } else {
            base.join(p)
        }
    };

    if !path_starts_with_ci(&candidate, &base) && !path_starts_with_ci(&candidate, &default_store) {
        return Err(format!(
            "write_receipt must stay inside .chisel/ or storage_dir, refused '{trimmed}'"
        ));
    }

    // Reject symlinks and Windows NTFS junctions/reparse points on every prefix down to `candidate`.
    if path_starts_with_ci(&candidate, &canon_root) {
        reject_reparse_below(&canon_root, &candidate, "write_receipt")?;
    }
    if path_starts_with_ci(&candidate, &base) {
        reject_reparse_below(&base, &candidate, "write_receipt")?;
    }
    if let Ok(meta) = fs::symlink_metadata(&candidate) {
        if os_trust::is_symlink_or_reparse(&meta) || meta.is_dir() {
            return Err(format!(
                "write_receipt: destination is a symlink, reparse point, or directory ({trimmed})"
            ));
        }
    }
    if let Some(existing) = candidate.ancestors().find(|a| a.exists()) {
        let canon_ex = fs::canonicalize(existing)
            .map(|c| strip_verbatim_prefix(&c))
            .map_err(|e| format!("write_receipt: cannot canonicalize parent: {e}"))?;
        let in_base = path_starts_with_ci(&canon_ex, &base)
            || path_starts_with_ci(&canon_ex, &default_store)
            || (canon_ex == canon_root && (!base.exists() || !default_store.exists()));
        if !in_base {
            return Err(format!(
                "write_receipt: destination escapes .chisel/storage_dir ({trimmed})"
            ));
        }
    }
    Ok(candidate)
}

fn path_starts_with_ci(path: &Path, base: &Path) -> bool {
    let p_s = normalize_separators(path);
    let b_s = normalize_separators(base).trim_end_matches('/').to_string();
    if cfg!(windows) {
        let pl = p_s.to_ascii_lowercase();
        let bl = b_s.to_ascii_lowercase();
        pl == bl || pl.starts_with(&format!("{bl}/"))
    } else {
        p_s == b_s || p_s.starts_with(&format!("{b_s}/"))
    }
}

/// Confirm canonicalized `path` stays strictly inside `canon_root` (no symlink escape).
pub fn ensure_within_root(
    path: &Path,
    canon_root: &Path,
    label: &str,
) -> Result<(), AllowlistError> {
    let canon = fs::canonicalize(path)
        .map(|p| strip_verbatim_prefix(&p))
        .map_err(|e| {
            AllowlistError::new(
                "allowlist_unsafe_path",
                format!("cannot canonicalize {label}: {e}"),
            )
        })?;
    let c_s = normalize_separators(&canon);
    let r_s = normalize_separators(canon_root)
        .trim_end_matches('/')
        .to_string();
    let inside = if cfg!(windows) {
        let cl = c_s.to_ascii_lowercase();
        let rl = r_s.to_ascii_lowercase();
        cl == rl || cl.starts_with(&format!("{rl}/"))
    } else {
        c_s == r_s || c_s.starts_with(&format!("{r_s}/"))
    };
    if !inside {
        return Err(AllowlistError::new(
            "allowlist_path_escape",
            format!("{label} escapes repository root"),
        ));
    }
    Ok(())
}

/// Verify that `entry.line_sha256` (`sha256-c1`) matches the live line on disk right now.
pub fn verify_live_line_hash(
    canon_root: &Path,
    entry: &AllowlistEntry,
) -> Result<(), AllowlistError> {
    let target = canon_root.join(&entry.path);
    reject_reparse_below(canon_root, &target, &entry.path)
        .map_err(|msg| AllowlistError::new("allowlist_symlink", msg))?;
    let meta = fs::symlink_metadata(&target).map_err(|e| {
        AllowlistError::new(
            "line_drifted",
            format!(
                "allowlist entry '{}' target '{}' missing: {e}",
                entry.id, entry.path
            ),
        )
    })?;
    if os_trust::is_symlink_or_reparse(&meta) || !meta.is_file() {
        return Err(AllowlistError::new(
            "allowlist_symlink",
            format!(
                "allowlist entry '{}' target '{}' is a symlink or non-regular file",
                entry.id, entry.path
            ),
        ));
    }
    ensure_within_root(&target, canon_root, &entry.path)?;
    let content = fs::read_to_string(&target).map_err(|e| {
        AllowlistError::new("line_drifted", format!("cannot read '{}': {e}", entry.path))
    })?;
    let line_text = content
        .split('\n')
        .nth(entry.line - 1)
        .map(|l| l.trim_end_matches('\r'))
        .ok_or_else(|| {
            AllowlistError::new(
                "line_drifted",
                format!(
                    "allowlist entry '{}' line {} out of bounds in '{}'",
                    entry.id, entry.line, entry.path
                ),
            )
        })?;
    let expected = Stamp::parse(&entry.line_sha256)
        .map_err(|e| AllowlistError::new("allowlist_bad_hash", e.to_string()))?;
    let verdict = stamp::verify(line_text.as_bytes(), &expected)
        .map_err(|e| AllowlistError::new("line_drifted", e.to_string()))?;
    if !verdict.matches {
        return Err(AllowlistError::new(
            "line_drifted",
            format!(
                "allowlist entry '{}' lineSha256 drifted at {}:{} (expected {}, actual {})",
                entry.id, entry.path, entry.line, entry.line_sha256, verdict.actual
            ),
        ));
    }
    Ok(())
}

/// Verify detached OpenSSH signature against `<os-home>/.config/sigillum/allowed_signers`
/// under dedicated namespace `-n sigillum-allowlist`.
pub fn verify_detached_sig(
    raw_allowlist: &[u8],
    sig_path: &Path,
) -> Result<String, AllowlistError> {
    verify_detached_sig_with(raw_allowlist, sig_path, None)
}

/// Library-only verification entrypoint accepting an explicit test `signers_override`
/// (CLI and MCP always pass `None`, resolving strictly via `os_trust::inspect_user_signers`).
pub fn verify_detached_sig_with(
    raw_allowlist: &[u8],
    sig_path: &Path,
    signers_override: Option<&Path>,
) -> Result<String, AllowlistError> {
    let signers = match signers_override {
        Some(p) => os_trust::inspect_explicit_signers(p)?,
        None => os_trust::inspect_user_signers()?,
    };
    let verifier = os_trust::system_ssh_keygen()?;
    let payload = stamp::canonicalise(raw_allowlist, Scheme::C1).map_err(|e| {
        AllowlistError::new("allowlist_invalid_utf8", format!("c1 canonicalise: {e}"))
    })?;
    let sig_plain = strip_verbatim_prefix(sig_path);
    let signers_plain = strip_verbatim_prefix(&signers);

    let find = run_ssh_keygen(
        &verifier,
        &[
            "-Y",
            "find-principals",
            "-f",
            &signers_plain.to_string_lossy(),
            "-s",
            &sig_plain.to_string_lossy(),
        ],
        None,
    )?;
    if !find.status.success() {
        return Err(AllowlistError::new(
            "sig_invalid",
            format!(
                "allowlist signature signer not trusted in allowed_signers: {}",
                String::from_utf8_lossy(&find.stderr).trim()
            ),
        ));
    }
    let principals: Vec<String> = String::from_utf8_lossy(&find.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
    if principals.is_empty() {
        return Err(AllowlistError::new(
            "sig_invalid",
            "no trusted principal matched allowlist signature",
        ));
    }

    let mut last_err = String::new();
    for principal in principals {
        // Verify first against sha256-c1 canonical text (Sigillum default), then raw bytes
        // if signed directly via `ssh-keygen -Y sign -n sigillum-allowlist allowlist.json`.
        for body in [&payload[..], raw_allowlist] {
            let verify = run_ssh_keygen(
                &verifier,
                &[
                    "-Y",
                    "verify",
                    "-f",
                    &signers_plain.to_string_lossy(),
                    "-I",
                    &principal,
                    "-n",
                    ALLOWLIST_NAMESPACE,
                    "-s",
                    &sig_plain.to_string_lossy(),
                ],
                Some(body),
            )?;
            if verify.status.success() {
                return Ok(principal);
            }
            last_err = String::from_utf8_lossy(&verify.stderr).trim().to_string();
        }
    }
    Err(AllowlistError::new(
        "sig_invalid",
        format!(
            "allowlist signature verification failed under namespace '{ALLOWLIST_NAMESPACE}': {last_err}"
        ),
    ))
}

fn run_ssh_keygen(
    verifier: &Path,
    args: &[&str],
    stdin_bytes: Option<&[u8]>,
) -> Result<std::process::Output, AllowlistError> {
    let mut cmd = os_trust::verifier_command(verifier);
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    if stdin_bytes.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    let mut child = cmd.spawn().map_err(|e| {
        AllowlistError::new(
            "ssh_keygen_missing",
            format!("cannot execute ssh-keygen to verify allowlist signature: {e}"),
        )
    })?;
    if let Some(bytes) = stdin_bytes {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(bytes);
        }
    }
    child.wait_with_output().map_err(|e| {
        AllowlistError::new("ssh_keygen_error", format!("ssh-keygen wait failed: {e}"))
    })
}
