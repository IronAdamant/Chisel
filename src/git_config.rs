//! Pure-Rust Git INI `[core] autocrlf` resolution for Windows `GIT_CONFIG_NOSYSTEM=1`.
//!
//! First principles: Chisel sets `GIT_CONFIG_NOSYSTEM=1` and `GIT_CONFIG_GLOBAL=NUL` to block
//! executable config hooks (`core.fsmonitor`, `credential.helper`, `diff.external`, etc.).
//! On standard Git for Windows, however, `C:\Program Files\Git\etc\gitconfig` sets
//! `core.autocrlf = true`; disabling system config causes clean CRLF checkouts to hash as raw
//! CRLF blobs that diverge from `HEAD^{tree}`. Reading ONLY the non-executable `core.autocrlf`
//! setting (`true` | `false` | `input`) in pure Rust from trusted `<GitInstallDir>/etc/gitconfig`
//! whenever the repository's local `.git/config` (including linked worktrees) does not override
//! it preserves exact `HEAD^{tree}` identity without ever executing system config directives.

use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::os_trust::is_symlink_or_reparse;
use crate::velum::root::strip_verbatim_prefix;

const MAX_GITCONFIG_BYTES: u64 = 256 * 1024;

/// Parse `core.autocrlf` (`true` | `false` | `input`) from Git INI config text.
/// Honors last-definition-wins semantics within `[core]` (case-insensitive) and ignores
/// subsections (`[core "sub"]`), comments (`#`/`;`), and other keys.
pub fn parse_core_autocrlf(text: &str) -> Option<&'static str> {
    let mut in_core = false;
    let mut found: Option<&'static str> = None;
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    for raw_line in body.lines() {
        let mut line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(after_open) = line.strip_prefix('[') {
            let Some(close) = after_open.find(']') else {
                continue;
            };
            in_core = after_open[..close].trim().eq_ignore_ascii_case("core");
            line = after_open[close + 1..].trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
        }
        if !in_core {
            continue;
        }
        let (key, raw_val) = match line.split_once('=') {
            Some((k, v)) => (k.trim(), Some(v)),
            None => (strip_ini_comment(line).trim(), None),
        };
        if !key.eq_ignore_ascii_case("autocrlf") {
            continue;
        }
        let val = match raw_val {
            None => "true".to_string(),
            Some(v) => unquote_ini_value(v),
        };
        match val.to_ascii_lowercase().as_str() {
            "true" | "yes" | "on" | "1" => found = Some("true"),
            "false" | "no" | "off" | "0" => found = Some("false"),
            "input" => found = Some("input"),
            _ => {}
        }
    }
    found
}

fn strip_ini_comment(s: &str) -> &str {
    let (mut in_quotes, mut escaped) = (false, false);
    for (i, ch) in s.char_indices() {
        if escaped {
            escaped = false;
        } else if ch == '\\' && in_quotes {
            escaped = true;
        } else if ch == '"' {
            in_quotes = !in_quotes;
        } else if !in_quotes && (ch == '#' || ch == ';') {
            return &s[..i];
        }
    }
    s
}

fn unquote_ini_value(raw: &str) -> String {
    let trimmed = strip_ini_comment(raw).trim();
    let mut out = String::with_capacity(trimmed.len());
    let (mut in_quotes, mut escaped) = (false, false);
    for ch in trimmed.chars() {
        if escaped {
            out.push(ch);
            escaped = false;
        } else if ch == '\\' && in_quotes {
            escaped = true;
        } else if ch == '"' {
            in_quotes = !in_quotes;
        } else {
            out.push(ch);
        }
    }
    out.trim().to_string()
}

fn read_bounded_non_reparse(path: &Path) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if is_symlink_or_reparse(&meta) || !meta.is_file() || meta.len() > MAX_GITCONFIG_BYTES {
        return None;
    }
    fs::read_to_string(path).ok()
}

fn is_trusted_non_reparse_file(path: &Path) -> bool {
    let plain = strip_verbatim_prefix(path);
    let mut cur = PathBuf::new();
    for comp in plain.components() {
        cur.push(comp.as_os_str());
        if matches!(comp, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        #[cfg(target_os = "macos")]
        if matches!(cur.to_str(), Some("/var" | "/tmp" | "/etc")) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&cur) else {
            return false;
        };
        if is_symlink_or_reparse(&meta) {
            return false;
        }
    }
    fs::symlink_metadata(&plain)
        .map(|m| !is_symlink_or_reparse(&m) && m.is_file() && m.len() <= MAX_GITCONFIG_BYTES)
        .unwrap_or(false)
}

/// Returns `true` when the repository's local `.git/config` (resolving linked worktree
/// `.git` file `gitdir:` + `commondir`, and `config.worktree`) explicitly sets `core.autocrlf`.
pub fn local_repo_sets_autocrlf(repo: &Path) -> bool {
    let abs = if repo.is_absolute() {
        strip_verbatim_prefix(repo)
    } else {
        std::env::current_dir()
            .map(|cwd| strip_verbatim_prefix(&cwd.join(repo)))
            .unwrap_or_else(|_| repo.to_path_buf())
    };
    let mut dir = abs;
    let gitdir = loop {
        let dot = dir.join(".git");
        if let Ok(meta) = fs::symlink_metadata(&dot) {
            if is_symlink_or_reparse(&meta) {
                return false;
            }
            if meta.is_dir() {
                break dot;
            }
            if meta.is_file() {
                let Some(text) = read_bounded_non_reparse(&dot) else {
                    return false;
                };
                let Some(target) = text.trim().strip_prefix("gitdir:").map(str::trim) else {
                    return false;
                };
                let p = PathBuf::from(target);
                break if p.is_absolute() { p } else { dir.join(p) };
            }
        }
        let Some(parent) = dir.parent() else {
            return false;
        };
        dir = parent.to_path_buf();
    };
    if fs::symlink_metadata(&gitdir).is_ok_and(|m| is_symlink_or_reparse(&m)) {
        return false;
    }
    let commondir = read_bounded_non_reparse(&gitdir.join("commondir"))
        .map(|c| {
            let p = PathBuf::from(c.trim());
            if p.is_absolute() {
                p
            } else {
                gitdir.join(p)
            }
        })
        .unwrap_or_else(|| gitdir.clone());
    if fs::symlink_metadata(&commondir).is_ok_and(|m| is_symlink_or_reparse(&m)) {
        return false;
    }
    let mut configs = vec![commondir.join("config")];
    if gitdir != commondir {
        configs.push(gitdir.join("config.worktree"));
        configs.push(gitdir.join("config"));
    }
    configs.iter().any(|cfg| {
        read_bounded_non_reparse(cfg).is_some_and(|text| parse_core_autocrlf(&text).is_some())
    })
}

/// Walk up from a trusted `git` executable (refusing symlinks/reparse points on every path
/// component) to read ONLY `[core] autocrlf` (`true`/`false`/`input`) from trusted
/// `<GitInstallDir>/etc/gitconfig`.
pub fn read_system_autocrlf_from_git_bin(git_bin: &Path) -> Option<&'static str> {
    let mut cur = git_bin.parent()?;
    for _ in 0..3 {
        let name = cur.file_name().and_then(|n| n.to_str())?;
        if name.eq_ignore_ascii_case("program files")
            || name.eq_ignore_ascii_case("program files (x86)")
            || name.eq_ignore_ascii_case("windows")
        {
            break;
        }
        let cand = cur.join("etc").join("gitconfig");
        if is_trusted_non_reparse_file(&cand) {
            if let Some(val) = read_bounded_non_reparse(&cand).and_then(|t| parse_core_autocrlf(&t))
            {
                return Some(val);
            }
        }
        cur = cur.parent()?;
    }
    None
}

/// Compute the `-c core.autocrlf=<val>` argument for a Windows git command scoped to `repo`.
pub(crate) fn effective_windows_autocrlf_arg(
    repo: Option<&Path>,
    git_bin: &Path,
) -> Option<&'static str> {
    #[cfg(windows)]
    {
        let repo = repo?;
        if local_repo_sets_autocrlf(repo) {
            return None;
        }
        match read_system_autocrlf_from_git_bin(git_bin)? {
            "true" => Some("core.autocrlf=true"),
            "false" => Some("core.autocrlf=false"),
            "input" => Some("core.autocrlf=input"),
            _ => None,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (repo, git_bin);
        None
    }
}
