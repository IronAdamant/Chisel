//! Chisel-local Law G4 symlink/junction and git-index mode `120000` guards.
//!
//! First principles: even before embedded `velum::git_union` is upgraded, Chisel's
//! `--corpus` and `--staged` gates must independently refuse:
//! 1. Git index mode `120000` symlinks (even on Windows `core.symlinks=false` checkouts
//!    where the working-tree entry looks like a regular file).
//! 2. Any file whose relative path traverses an in-repo symlink or Windows NTFS
//!    directory junction (`FILE_ATTRIBUTE_REPARSE_POINT`).
//! 3. Any `GIT_DIR` / `GIT_WORK_TREE` / `GIT_INDEX_FILE` / `GIT_COMMON_DIR` environment
//!    hijack when collecting staged paths.

use crate::git::safe_git_command_for_repo;
use crate::os_trust::{is_symlink_or_reparse, trusted_git_executable};
use crate::velum::git_union::{
    compute_union_paths, parse_staged_symlinks, DenominatorAccounting, GitUnionError,
    GitUnionResult, DENOMINATOR_SOURCE,
};
use crate::velum::root::{
    has_ntfs_ads, normalize_separators, strip_verbatim_prefix, validate_root_path,
};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

/// Collect all normalized repository-relative paths stored with git index mode `120000`
/// (symbolic link) via NUL-delimited `git ls-files --stage -z`.
pub fn staged_symlink_paths(repo_root: &Path) -> Result<BTreeSet<String>, (i32, String)> {
    let mut cmd = safe_git_command_for_repo(Some(repo_root), true);
    let out = cmd
        .args(["ls-files", "--stage", "-z"])
        .current_dir(repo_root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| (-1, format!("git ls-files --stage failed: {e}")))?;
    let code = out.status.code().unwrap_or(-1);
    if !out.status.success() {
        return Err((
            code,
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    let mut symlinks = BTreeSet::new();
    for entry in out.stdout.split(|&b| b == 0) {
        if entry.is_empty() {
            continue;
        }
        let Some(tab) = entry.iter().position(|&b| b == b'\t') else {
            continue;
        };
        let meta = &entry[..tab];
        if !meta.starts_with(b"120000 ") {
            continue;
        }
        if let Ok(path) = std::str::from_utf8(&entry[tab + 1..]) {
            let norm = path.replace('\\', "/");
            if !norm.is_empty() {
                symlinks.insert(norm);
            }
        }
    }
    Ok(symlinks)
}

/// Safely join a normalized repo-relative path onto `canon_root`, rejecting `..`,
/// absolute roots, drive prefixes, NUL bytes, and NTFS ADS colons.
fn join_safe_rel(canon_root: &Path, rel: &str) -> Option<PathBuf> {
    if rel.is_empty() || rel.contains('\0') || rel.contains(':') {
        return None;
    }
    let p = Path::new(rel);
    if has_ntfs_ads(p) {
        return None;
    }
    let mut joined = canon_root.to_path_buf();
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => joined.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(joined)
}

pub(crate) fn is_within_root(canon_path: &Path, canon_root: &Path) -> bool {
    let p_s = normalize_separators(canon_path);
    let r_s = normalize_separators(canon_root)
        .trim_end_matches('/')
        .to_string();
    if cfg!(windows) {
        let pl = p_s.to_ascii_lowercase();
        let rl = r_s.to_ascii_lowercase();
        pl == rl || pl.starts_with(&format!("{rl}/"))
    } else {
        p_s == r_s || p_s.starts_with(&format!("{r_s}/"))
    }
}

/// Returns `true` when `rel` under `canon_root` is unsafe, missing, a symlink/reparse
/// point, traverses any ancestor symlink or NTFS directory junction, is not a regular
/// file, or canonicalizes outside `canon_root`.
pub fn is_unsafe_or_reparse_rel(canon_root: &Path, rel: &str) -> bool {
    let Some(full) = join_safe_rel(canon_root, rel) else {
        return true;
    };
    let mut cur = canon_root.to_path_buf();
    for comp in Path::new(rel).components() {
        if let Component::Normal(seg) = comp {
            cur.push(seg);
            match fs::symlink_metadata(&cur) {
                Ok(meta) if is_symlink_or_reparse(&meta) => return true,
                Ok(_) => {}
                Err(_) => return true,
            }
        }
    }
    let Ok(meta) = fs::symlink_metadata(&full) else {
        return true;
    };
    if is_symlink_or_reparse(&meta) || !meta.is_file() {
        return true;
    }
    match fs::canonicalize(&full) {
        Ok(canon_file) => !is_within_root(&strip_verbatim_prefix(&canon_file), canon_root),
        Err(_) => true,
    }
}

/// Filter `files` produced by `velum::git_union` against staged `120000` symlinks and
/// in-repo ancestor symlinks / Windows NTFS directory junctions, incrementing
/// `accounting.skipped_file_count` so Law G4 fails closed whenever any are found.
pub fn audit_corpus_paths(
    canon_root: &Path,
    files: &mut Vec<String>,
    accounting: &mut DenominatorAccounting,
) {
    let staged_120000 = match staged_symlink_paths(canon_root) {
        Ok(set) => set,
        Err((code, _)) => {
            if accounting.subprocess_exit_code == 0 {
                accounting.subprocess_exit_code = if code == 0 { -1 } else { code };
            }
            accounting.skipped_file_count += 1;
            return;
        }
    };
    let mut kept = Vec::with_capacity(files.len());
    for rel in files.drain(..) {
        if staged_120000.contains(&rel) || is_unsafe_or_reparse_rel(canon_root, &rel) {
            accounting.skipped_file_count += 1;
        } else {
            kept.push(rel);
        }
    }
    *files = kept;
    accounting.scanned_file_count = files.len();
}

/// Filter repo-relative paths strictly to regular, non-symlink, non-reparse files
/// whose canonical paths stay inside canonical `root`.
pub(crate) fn filter_contained_rel_paths(root: &Path, paths: Vec<String>) -> Vec<String> {
    let Ok(canon_raw) = fs::canonicalize(root) else {
        return Vec::new();
    };
    let canon_root = strip_verbatim_prefix(&canon_raw);
    paths
        .into_iter()
        .filter(|rel| !is_unsafe_or_reparse_rel(&canon_root, rel))
        .collect()
}

fn run_hardened_git_ls_files(repo_root: &Path, args: &[&str]) -> Result<Vec<u8>, GitUnionError> {
    let git_bin =
        trusted_git_executable().map_err(|message| GitUnionError::SpawnFailed { message })?;
    let mut cmd = Command::new(git_bin);
    crate::git::strip_git_override_envs(&mut cmd);
    let output = cmd
        .arg("--no-optional-locks")
        .args(["-c", "core.fsmonitor=false"])
        .args(args)
        .current_dir(repo_root)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| GitUnionError::SpawnFailed {
            message: e.to_string(),
        })?;
    let exit_code = output.status.code().unwrap_or(-1);
    if !output.status.success() {
        return Err(GitUnionError::SubprocessFailed {
            command: format!("git {}", args.join(" ")),
            exit_code,
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    Ok(output.stdout)
}

fn has_reparse_ancestor_rel(canon_root: &Path, rel: &str) -> bool {
    let mut cur = canon_root.to_path_buf();
    let mut segs = rel.split('/').peekable();
    while let Some(seg) = segs.next() {
        if segs.peek().is_none() {
            break;
        }
        cur.push(seg);
        if fs::symlink_metadata(&cur).is_ok_and(|m| is_symlink_or_reparse(&m)) {
            return true;
        }
    }
    false
}

/// Hardened Law G4 working-tree denominator collector using trusted OS `git.exe`,
/// case-insensitive `GIT_*` env scrubbing, `GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=NUL`,
/// `-c core.fsmonitor=false`, staged `120000` detection, and symlink/reparse containment.
pub fn collect_git_union_checked(
    repo_root: &Path,
    allow_home_root: bool,
) -> Result<GitUnionResult, GitUnionError> {
    let validated =
        validate_root_path(repo_root, allow_home_root).map_err(GitUnionError::InvalidRoot)?;
    let canon_root = fs::canonicalize(&validated)
        .map(|p| strip_verbatim_prefix(&p))
        .unwrap_or(validated);
    let union_z = run_hardened_git_ls_files(
        &canon_root,
        &[
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ],
    )?;
    let deleted_z = run_hardened_git_ls_files(&canon_root, &["ls-files", "--deleted", "-z"])?;
    let stage_z =
        run_hardened_git_ls_files(&canon_root, &["ls-files", "--cached", "--stage", "-z"])?;
    let staged_symlinks = parse_staged_symlinks(&stage_z);
    let (candidates, invalid_utf8) = compute_union_paths(&union_z, &deleted_z);
    let mut files = Vec::with_capacity(candidates.len());
    let mut symlink_escapes = Vec::new();
    let mut skipped_entries = invalid_utf8;
    for rel in candidates {
        let Some(full) = join_safe_rel(&canon_root, &rel) else {
            skipped_entries.push(rel);
            continue;
        };
        let anc_link = has_reparse_ancestor_rel(&canon_root, &rel);
        let sym_meta = if anc_link {
            None
        } else {
            match fs::symlink_metadata(&full) {
                Ok(m) => Some(m),
                Err(_) => {
                    skipped_entries.push(rel);
                    continue;
                }
            }
        };
        if anc_link || sym_meta.as_ref().is_some_and(is_symlink_or_reparse) {
            let escaped = match fs::canonicalize(&full) {
                Ok(t) => !is_within_root(&strip_verbatim_prefix(&t), &canon_root),
                Err(_) => true,
            };
            if escaped {
                symlink_escapes.push(rel.clone());
                skipped_entries.push(rel);
            } else {
                skipped_entries.push(format!("{rel} (in_repo_symlink)"));
            }
            continue;
        }
        if staged_symlinks.contains(&rel) {
            skipped_entries.push(format!("{rel} (in_repo_symlink)"));
            continue;
        }
        let ft = sym_meta.expect("checked").file_type();
        if ft.is_dir() {
            continue;
        }
        if !ft.is_file() {
            skipped_entries.push(rel);
            continue;
        }
        match fs::canonicalize(&full) {
            Ok(cf) if is_within_root(&strip_verbatim_prefix(&cf), &canon_root) => files.push(rel),
            _ => {
                symlink_escapes.push(rel.clone());
                skipped_entries.push(rel);
            }
        }
    }
    let accounting = DenominatorAccounting {
        source: DENOMINATOR_SOURCE,
        scanned_file_count: files.len(),
        skipped_file_count: skipped_entries.len(),
        skipped_rule_count: 0,
        subprocess_exit_code: 0,
        headers_included: true,
        tests_and_gates_included: true,
    };
    Ok(GitUnionResult {
        repo_root: canon_root,
        files,
        accounting,
        symlink_escapes,
        skipped_entries,
    })
}

/// Collect git-staged paths (ACMR) using NUL-delimited `git diff --cached -z` with git
/// override env vars stripped, rejecting symlinks, NTFS directory junctions, mode `120000`
/// entries, and out-of-repo escapes by incrementing `skipped_count` (Law G4 fail-closed).
pub fn collect_staged_files_checked(
    canon_root: &Path,
) -> Result<(Vec<String>, usize), (i32, String)> {
    let mut cmd = safe_git_command_for_repo(Some(canon_root), true);
    let out = cmd
        .args([
            "diff",
            "--cached",
            "--name-only",
            "--diff-filter=ACMR",
            "-z",
        ])
        .current_dir(canon_root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| (-1, format!("git diff --cached failed: {e}")))?;
    let code = out.status.code().unwrap_or(-1);
    if !out.status.success() {
        return Err((
            code,
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    let (paths, invalid) = crate::velum::git_union::compute_union_paths(&out.stdout, &[]);
    if !invalid.is_empty() {
        return Err((1, "non-UTF-8 staged file path encountered".into()));
    }
    let staged_120000 = staged_symlink_paths(canon_root)?;
    let mut safe = Vec::with_capacity(paths.len());
    let mut skipped = 0usize;
    for rel in paths {
        if staged_120000.contains(&rel) || is_unsafe_or_reparse_rel(canon_root, &rel) {
            skipped += 1;
        } else {
            safe.push(rel);
        }
    }
    Ok((safe, skipped))
}
