//! Pure-Rust Git `core.autocrlf` discovery for Windows `GIT_CONFIG_NOSYSTEM=1` safety.
//!
//! When `GIT_CONFIG_NOSYSTEM=1` is set to block untrusted hooks, filters, and `core.fsmonitor`
//! commands, Git for Windows also stops reading `<GitInstallDir>/etc/gitconfig` (which sets
//! `core.autocrlf = true`). This module inspects the repository's local `.git/config` (handling
//! UTF-8 BOMs, bare boolean keys, main-worktree `extensions.worktreeConfig` + `config.worktree`,
//! and linked worktrees via `.git` `gitdir:` + `commondir` + `config.worktree`) and, ONLY when
//! local config does not explicitly configure `core.autocrlf`, reads ONLY a safe `core.autocrlf`
//! value (`"true"` | `"false"` | `"input"`) from `<GitInstallDir>/etc/gitconfig` with strict
//! symlink, reparse-point, and size guards.

use std::env;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use super::root::{discover_git_root, is_filesystem_root, strip_verbatim_prefix};

/// Maximum bytes read from a single gitconfig file (`64 KiB`).
pub const MAX_GITCONFIG_BYTES: u64 = 64 * 1024;

/// Maximum bytes read from a `.git` gitfile or worktree `commondir` pointer (`4 KiB`).
const MAX_POINTER_FILE_BYTES: u64 = 4096;

/// Returns `true` if `meta` has the Windows `FILE_ATTRIBUTE_REPARSE_POINT` bit (`0x0400`).
pub(super) fn is_reparse_point(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        (meta.file_attributes() & 0x0400) != 0
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink() || is_reparse_point(meta)
}

enum SafeRead {
    Missing,
    Ok(String),
    Rejected,
}

fn read_safe_utf8_file(path: &Path, max_bytes: u64) -> SafeRead {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return SafeRead::Missing,
        Err(_) => return SafeRead::Rejected,
    };
    if is_symlink_or_reparse(&meta) || !meta.file_type().is_file() || meta.len() > max_bytes {
        return SafeRead::Rejected;
    }
    let Ok(file) = File::open(path) else {
        return SafeRead::Rejected;
    };
    let mut buf = Vec::new();
    if file.take(max_bytes + 1).read_to_end(&mut buf).is_err() || buf.len() as u64 > max_bytes {
        return SafeRead::Rejected;
    }
    match String::from_utf8(buf) {
        Ok(s) => SafeRead::Ok(s),
        Err(_) => SafeRead::Rejected,
    }
}

fn strip_gitconfig_comment(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, &b) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_quotes && b == b'\\' {
            escaped = true;
            continue;
        }
        if b == b'"' {
            in_quotes = !in_quotes;
            continue;
        }
        if !in_quotes && (b == b'#' || b == b';') {
            return &s[..idx];
        }
    }
    s
}

fn unquote_gitconfig_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.trim().chars();
    let mut in_quotes = false;
    while let Some(ch) = chars.next() {
        if in_quotes && ch == '\\' {
            if let Some(esc) = chars.next() {
                match esc {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'b' => out.push('\x08'),
                    other => out.push(other),
                }
            }
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        out.push(ch);
    }
    out
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum ConfigSection {
    Other,
    Core,
    Extensions,
}

#[derive(Default)]
struct GitConfigInfo {
    saw_core_autocrlf: bool,
    safe_core_autocrlf: Option<&'static str>,
    worktree_config_enabled: bool,
}

fn parse_git_bool(raw: &str) -> Option<bool> {
    let norm = unquote_gitconfig_value(raw);
    let t = norm.trim();
    if t.eq_ignore_ascii_case("true")
        || t.eq_ignore_ascii_case("yes")
        || t.eq_ignore_ascii_case("on")
        || t == "1"
    {
        Some(true)
    } else if t.is_empty()
        || t.eq_ignore_ascii_case("false")
        || t.eq_ignore_ascii_case("no")
        || t.eq_ignore_ascii_case("off")
        || t == "0"
    {
        Some(false)
    } else {
        None
    }
}

fn parse_section_entry(section: ConfigSection, entry: &str, info: &mut GitConfigInfo) {
    let clean = strip_gitconfig_comment(entry).trim();
    if clean.is_empty() {
        return;
    }
    match section {
        ConfigSection::Core => {
            if let Some((k, v)) = clean.split_once('=') {
                if k.trim().eq_ignore_ascii_case("autocrlf") {
                    info.saw_core_autocrlf = true;
                    let norm = unquote_gitconfig_value(v);
                    let t = norm.trim();
                    info.safe_core_autocrlf = if t.eq_ignore_ascii_case("true") {
                        Some("true")
                    } else if t.eq_ignore_ascii_case("false") {
                        Some("false")
                    } else if t.eq_ignore_ascii_case("input") {
                        Some("input")
                    } else {
                        None
                    };
                }
            } else if clean.eq_ignore_ascii_case("autocrlf") {
                // Git config treats a bare key with no `=` as boolean `true`.
                info.saw_core_autocrlf = true;
                info.safe_core_autocrlf = Some("true");
            }
        }
        ConfigSection::Extensions => {
            if let Some((k, v)) = clean.split_once('=') {
                if k.trim().eq_ignore_ascii_case("worktreeconfig") {
                    info.worktree_config_enabled = parse_git_bool(v).unwrap_or(false);
                }
            } else if clean.eq_ignore_ascii_case("worktreeconfig") {
                // Git config treats a bare key with no `=` as boolean `true`.
                info.worktree_config_enabled = true;
            }
        }
        ConfigSection::Other => {}
    }
}

fn parse_git_config_info(text: &str) -> GitConfigInfo {
    let body = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut section = ConfigSection::Other;
    let mut info = GitConfigInfo::default();

    for raw_line in body.lines() {
        let trimmed = raw_line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if let Some(after_open) = trimmed.strip_prefix('[') {
            if let Some(close_idx) = after_open.find(']') {
                let header = &after_open[..close_idx];
                section = if header.eq_ignore_ascii_case("core") {
                    ConfigSection::Core
                } else if header.eq_ignore_ascii_case("extensions") {
                    ConfigSection::Extensions
                } else {
                    ConfigSection::Other
                };
                let rest = &after_open[close_idx + 1..];
                if section != ConfigSection::Other && !rest.trim().is_empty() {
                    parse_section_entry(section, rest, &mut info);
                }
            } else {
                section = ConfigSection::Other;
            }
            continue;
        }
        if section != ConfigSection::Other {
            parse_section_entry(section, trimmed, &mut info);
        }
    }

    info
}

/// Extracts ONLY a safe `[core] autocrlf` value (`"true"` | `"false"` | `"input"`) from
/// a Git config file body, stripping any leading UTF-8 BOM, supporting bare boolean
/// `autocrlf` keys, and ignoring `[core "subsection"]` headers and `#`/`;` comments.
pub fn parse_core_autocrlf(text: &str) -> Option<&'static str> {
    parse_git_config_info(text).safe_core_autocrlf
}

fn path_eq_component(a: Component<'_>, b: Component<'_>) -> bool {
    #[cfg(windows)]
    {
        match (a, b) {
            (Component::Normal(x), Component::Normal(y)) => x
                .to_string_lossy()
                .eq_ignore_ascii_case(&y.to_string_lossy()),
            (Component::Prefix(x), Component::Prefix(y)) => x
                .as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(&y.as_os_str().to_string_lossy()),
            _ => a == b,
        }
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

fn verify_dir_no_reparse(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| !is_symlink_or_reparse(&m) && m.is_dir())
}

fn walk_safe_components(cur: &mut PathBuf, comps: &[Component<'_>]) -> Option<()> {
    for &comp in comps {
        match comp {
            Component::CurDir => continue,
            Component::ParentDir => {
                if !verify_dir_no_reparse(cur) || !cur.pop() || !verify_dir_no_reparse(cur) {
                    return None;
                }
            }
            Component::Normal(seg) => {
                cur.push(seg);
                if !verify_dir_no_reparse(cur) {
                    return None;
                }
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    verify_dir_no_reparse(cur).then_some(())
}

fn resolve_safe_dir(base: &Path, target: &str) -> Option<PathBuf> {
    let t = target.trim();
    if t.is_empty() || t.contains('\0') {
        return None;
    }
    let tp = Path::new(t);
    let base_clean = strip_verbatim_prefix(base);
    if tp.is_absolute() {
        let target_clean = strip_verbatim_prefix(tp);
        let base_comps: Vec<Component<'_>> = base_clean.components().collect();
        let target_comps: Vec<Component<'_>> = target_clean.components().collect();
        let common_len = base_comps
            .iter()
            .zip(target_comps.iter())
            .take_while(|&(&a, &b)| path_eq_component(a, b))
            .count();
        let root_len = target_comps
            .iter()
            .take_while(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
            .count();
        let start = common_len.max(root_len);
        let mut cur = PathBuf::new();
        for &c in &target_comps[..start] {
            cur.push(c.as_os_str());
        }
        walk_safe_components(&mut cur, &target_comps[start..])?;
        Some(cur)
    } else {
        let mut cur = base_clean;
        let rel_comps: Vec<Component<'_>> = tp.components().collect();
        walk_safe_components(&mut cur, &rel_comps)?;
        Some(cur)
    }
}

fn resolve_git_dir(repo_root: &Path) -> Option<Option<PathBuf>> {
    let abs_repo = if repo_root.is_relative() {
        env::current_dir().ok()?.join(repo_root)
    } else {
        repo_root.to_path_buf()
    };
    let root = match fs::symlink_metadata(abs_repo.join(".git")) {
        Ok(_) => strip_verbatim_prefix(&abs_repo),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            match discover_git_root(&abs_repo, false) {
                Ok(r) => r,
                Err(_) => return Some(None),
            }
        }
        Err(_) => return None,
    };

    let dot_git = root.join(".git");
    let meta = fs::symlink_metadata(&dot_git).ok()?;
    if is_symlink_or_reparse(&meta) {
        return None;
    }

    if meta.is_dir() {
        Some(Some(dot_git))
    } else if meta.is_file() {
        let SafeRead::Ok(txt) = read_safe_utf8_file(&dot_git, MAX_POINTER_FILE_BYTES) else {
            return None;
        };
        let target = txt.lines().next()?.trim().strip_prefix("gitdir:")?;
        let dir = resolve_safe_dir(&root, target)?;
        Some(Some(dir))
    } else {
        None
    }
}

fn read_config_info(path: &Path) -> Option<Option<GitConfigInfo>> {
    match read_safe_utf8_file(path, MAX_GITCONFIG_BYTES) {
        SafeRead::Missing => Some(None),
        SafeRead::Rejected => None,
        SafeRead::Ok(text) => Some(Some(parse_git_config_info(&text))),
    }
}

fn local_sets_core_autocrlf(repo_root: &Path) -> Option<bool> {
    let Some(git_dir) = resolve_git_dir(repo_root)? else {
        return Some(false);
    };

    let mut check_worktree_config = false;
    if let Some(info) = read_config_info(&git_dir.join("config"))? {
        if info.saw_core_autocrlf {
            return Some(true);
        }
        check_worktree_config = info.worktree_config_enabled;
    }

    match read_safe_utf8_file(&git_dir.join("commondir"), MAX_POINTER_FILE_BYTES) {
        SafeRead::Missing => {
            if check_worktree_config {
                if let Some(wt_info) = read_config_info(&git_dir.join("config.worktree"))? {
                    if wt_info.saw_core_autocrlf {
                        return Some(true);
                    }
                }
            }
        }
        SafeRead::Rejected => return None,
        SafeRead::Ok(txt) => {
            let line = txt.lines().next().unwrap_or("");
            let common = resolve_safe_dir(&git_dir, line)?;
            if let Some(wt_info) = read_config_info(&git_dir.join("config.worktree"))? {
                if wt_info.saw_core_autocrlf {
                    return Some(true);
                }
            }
            if let Some(common_info) = read_config_info(&common.join("config"))? {
                if common_info.saw_core_autocrlf {
                    return Some(true);
                }
            }
        }
    }
    Some(false)
}

fn read_system_git_autocrlf(git_bin: &Path) -> Option<&'static str> {
    let meta = fs::symlink_metadata(git_bin).ok()?;
    if is_symlink_or_reparse(&meta) || !meta.is_file() {
        return None;
    }
    if let Some(parent) = git_bin.parent() {
        if !verify_dir_no_reparse(parent) {
            return None;
        }
    }
    let base = fs::canonicalize(git_bin)
        .map(|p| strip_verbatim_prefix(&p))
        .unwrap_or_else(|_| strip_verbatim_prefix(git_bin));

    // Walk up 1..=3 levels from `git_bin`'s parent directory:
    // - `cmd/git.exe` or `bin/git.exe` -> `../etc/gitconfig`
    // - `mingw64/bin/git.exe` -> `../../etc/gitconfig`
    // - `mingw64/libexec/git-core/git.exe` -> `../../../etc/gitconfig`
    for dir in base.ancestors().skip(2).take(3) {
        if is_filesystem_root(dir) {
            break;
        }
        let etc_dir = dir.join("etc");
        match fs::symlink_metadata(&etc_dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return None,
            Ok(m) if is_symlink_or_reparse(&m) || !m.is_dir() => return None,
            Ok(_) => {}
        }
        match read_safe_utf8_file(&etc_dir.join("gitconfig"), MAX_GITCONFIG_BYTES) {
            SafeRead::Missing => continue,
            SafeRead::Rejected => return None,
            SafeRead::Ok(text) => {
                if let Some(val) = parse_core_autocrlf(&text) {
                    return Some(val);
                }
            }
        }
    }
    None
}

/// Returns `Some("core.autocrlf=<true|false|input>")` from `<GitInstallDir>/etc/gitconfig`
/// when the repository's local `.git/config` (resolving main-worktree
/// `extensions.worktreeConfig` + `config.worktree`, and linked worktree `gitdir:` +
/// `commondir` + `config.worktree`) does NOT explicitly set `core.autocrlf`.
///
/// Pure Rust, zero external execution, refuses symlinks/reparse points and files over `64 KiB`,
/// strips leading UTF-8 BOMs, supports bare boolean keys, and never overrides an explicit
/// local repository `core.autocrlf` setting.
pub fn windows_system_autocrlf_arg(git_bin: &Path, repo_root: &Path) -> Option<String> {
    if local_sets_core_autocrlf(repo_root) != Some(false) {
        return None;
    }
    let val = read_system_git_autocrlf(git_bin)?;
    Some(format!("core.autocrlf={val}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_core_autocrlf_bom_bare_and_worktree_extension() {
        let cfg = "\u{FEFF}[core]\n\tautocrlf = true # win\n[core \"sub\"]\n\tautocrlf = false\n";
        assert_eq!(parse_core_autocrlf(cfg), Some("true"));
        assert_eq!(
            parse_core_autocrlf("[core] autocrlf = \"input\"\n"),
            Some("input")
        );
        assert_eq!(
            parse_core_autocrlf("\u{FEFF}[core]\n\tautocrlf\n"),
            Some("true")
        );
        assert_eq!(parse_core_autocrlf("[core]\n\tautocrlf = evil\n"), None);
        assert!(
            parse_git_config_info("\u{FEFF}[extensions]\n\tworktreeConfig = true\n")
                .worktree_config_enabled
        );
        assert!(parse_git_config_info("[extensions]\n\tworktreeConfig\n").worktree_config_enabled);
        assert!(
            !parse_git_config_info(
                "[extensions]\n\tworktreeConfig = true\n\tworktreeConfig = false\n"
            )
            .worktree_config_enabled
        );
    }
}
