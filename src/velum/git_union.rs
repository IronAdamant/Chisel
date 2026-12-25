//! Law G4 exact working-tree file denominator and zero-skip accounting.
//!
//! Computes `git -c core.fsmonitor=false --no-optional-locks ls-files --cached --others --exclude-standard -z`
//! minus `--deleted -z`, resolving a trusted OS `git` binary and scrubbing all `GIT_*`
//! environment variables case-insensitively before execution.

use std::collections::BTreeSet;
use std::env;
use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use super::git_config::is_reparse_point;
pub use super::git_config::windows_system_autocrlf_arg;
use super::json::JsonValue;
use super::root::{normalize_separators, strip_verbatim_prefix, validate_root_path, RootError};

/// Denominator provenance label required by Law G4 accounting envelopes.
pub const DENOMINATOR_SOURCE: &str = "git-union-minus-deleted";

/// C/C++ header extensions that Law G4 scanners must always preserve.
pub const C_CPP_HEADER_EXTENSIONS: &[&str] = &["h", "hh", "hpp", "hxx", "inl", "ipp"];

/// Failure returned when the Law G4 git file-union subprocess cannot complete cleanly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitUnionError {
    InvalidRoot(RootError),
    SpawnFailed {
        message: String,
    },
    SubprocessFailed {
        command: String,
        exit_code: i32,
        stderr: String,
    },
}

impl GitUnionError {
    pub fn exit_code(&self) -> i32 {
        match self {
            GitUnionError::SubprocessFailed { exit_code, .. } => *exit_code,
            GitUnionError::InvalidRoot(_) | GitUnionError::SpawnFailed { .. } => -1,
        }
    }
}

impl fmt::Display for GitUnionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GitUnionError::InvalidRoot(e) => write!(f, "invalid repository root: {e}"),
            GitUnionError::SpawnFailed { message } => write!(f, "failed to invoke git: {message}"),
            GitUnionError::SubprocessFailed {
                command,
                exit_code,
                stderr,
            } => {
                write!(
                    f,
                    "git denominator command '{command}' exited {exit_code}: {}",
                    stderr.trim()
                )
            }
        }
    }
}

impl Error for GitUnionError {}

/// Law G4 zero-skip accounting metadata emitted by static gates and runners.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DenominatorAccounting {
    pub source: &'static str,
    pub scanned_file_count: usize,
    pub skipped_file_count: usize,
    pub skipped_rule_count: usize,
    pub subprocess_exit_code: i32,
    pub headers_included: bool,
    pub tests_and_gates_included: bool,
}

impl DenominatorAccounting {
    pub fn fail_closed_reason(&self) -> Option<&'static str> {
        if self.subprocess_exit_code != 0 {
            Some("analyzer_crash_or_error")
        } else if self.scanned_file_count == 0 {
            Some("empty_denominator")
        } else if self.skipped_file_count > 0 {
            Some("incomplete_scan")
        } else if self.skipped_rule_count > 0 {
            Some("incomplete_ruleset")
        } else {
            None
        }
    }

    pub fn is_valid(&self) -> bool {
        self.fail_closed_reason().is_none()
    }

    pub fn to_json(&self) -> JsonValue {
        let int = |n: usize| JsonValue::Int(n as i64);
        let denominator = JsonValue::object(vec![
            ("source", JsonValue::Str(self.source.to_string())),
            ("scanned_file_count", int(self.scanned_file_count)),
            ("skipped_file_count", int(self.skipped_file_count)),
            ("skipped_rule_count", int(self.skipped_rule_count)),
            ("headers_included", JsonValue::Bool(self.headers_included)),
            (
                "tests_and_gates_included",
                JsonValue::Bool(self.tests_and_gates_included),
            ),
        ]);
        JsonValue::object(vec![
            ("denominator", denominator),
            (
                "subprocess_exit_code",
                JsonValue::Int(i64::from(self.subprocess_exit_code)),
            ),
        ])
    }
}

/// Complete Law G4 denominator output for a git repository working tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitUnionResult {
    pub repo_root: PathBuf,
    pub files: Vec<String>,
    pub accounting: DenominatorAccounting,
    pub symlink_escapes: Vec<String>,
    pub skipped_entries: Vec<String>,
}

/// Normalises a relative repository path to `/`, collapsing duplicate slashes and `./`.
pub fn normalize_rel_path(raw: &str) -> String {
    raw.replace('\\', "/")
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// Returns `true` if `rel_path` ends with a preserved C/C++ header extension.
pub fn is_c_cpp_header(rel_path: &str) -> bool {
    rel_path
        .rsplit('/')
        .next()
        .unwrap_or(rel_path)
        .rsplit_once('.')
        .is_some_and(|(_, ext)| {
            C_CPP_HEADER_EXTENSIONS
                .iter()
                .any(|h| ext.eq_ignore_ascii_case(h))
        })
}

/// Returns `true` if `rel_path` lies inside an executable `tests/**` or `gates/**` tree.
pub fn is_tests_or_gates_path(rel_path: &str) -> bool {
    let norm = normalize_rel_path(rel_path);
    norm.starts_with("tests/")
        || norm.starts_with("gates/")
        || norm.contains("/tests/")
        || norm.contains("/gates/")
}

fn parse_z_paths(raw: &[u8], invalid: &mut Vec<String>) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    for entry in raw.split(|&b| b == 0).filter(|e| !e.is_empty()) {
        match std::str::from_utf8(entry) {
            Ok(s) => {
                let norm = normalize_rel_path(s);
                if !norm.is_empty() {
                    set.insert(norm);
                }
            }
            Err(_) => invalid.push(String::from_utf8_lossy(entry).into_owned()),
        }
    }
    set
}

/// Parses NUL-delimited (`-z`) `git ls-files` outputs into sorted, deduped,
/// `/`-normalised relative paths (`tracked_and_untracked - deleted`) plus any
/// non-UTF-8 entries recorded lossily so fail-closed accounting never hides them.
pub fn compute_union_paths(
    tracked_and_untracked_z: &[u8],
    deleted_z: &[u8],
) -> (Vec<String>, Vec<String>) {
    let mut invalid = Vec::new();
    let deleted = parse_z_paths(deleted_z, &mut invalid);
    let union = parse_z_paths(tracked_and_untracked_z, &mut invalid);
    (
        union.into_iter().filter(|p| !deleted.contains(p)).collect(),
        invalid,
    )
}

/// Extracts normalised paths of git index entries with symlink mode `120000`.
pub fn parse_staged_symlinks(stage_z: &[u8]) -> BTreeSet<String> {
    stage_z
        .split(|&b| b == 0)
        .filter_map(|e| {
            let tab = e.iter().position(|&b| b == b'\t')?;
            e[..tab]
                .starts_with(b"120000 ")
                .then(|| std::str::from_utf8(&e[tab + 1..]).ok())?
                .map(normalize_rel_path)
                .filter(|s| !s.is_empty())
        })
        .collect()
}

fn has_exe_ext(p: &Path) -> bool {
    !cfg!(windows)
        || p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
}

fn is_trusted_git_candidate(cand: &Path, untrusted_roots: &[PathBuf]) -> bool {
    if !cand.is_absolute() || !has_exe_ext(cand) {
        return false;
    }
    let Ok(meta) = fs::metadata(cand) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if (meta.permissions().mode() & 0o111) == 0 {
            return false;
        }
    }
    let canon = fs::canonicalize(cand)
        .map(|p| strip_verbatim_prefix(&p))
        .unwrap_or_else(|_| strip_verbatim_prefix(cand));
    has_exe_ext(&canon) && !untrusted_roots.iter().any(|r| is_within_root(&canon, r))
}

fn collect_untrusted_roots(repo_root: Option<&Path>) -> Vec<PathBuf> {
    let mut raw: Vec<PathBuf> = repo_root.into_iter().map(Path::to_path_buf).collect();
    raw.extend(env::current_dir().ok());
    raw.push(env::temp_dir());
    raw.extend(
        ["TEMP", "TMP", "TMPDIR"]
            .into_iter()
            .filter_map(|v| env::var_os(v).filter(|s| !s.is_empty()).map(PathBuf::from)),
    );
    let mut out = Vec::with_capacity(raw.len() * 2);
    for p in raw {
        let s = strip_verbatim_prefix(&p);
        if let Ok(c) = fs::canonicalize(&s) {
            out.push(strip_verbatim_prefix(&c));
        }
        out.push(s);
    }
    out
}

/// Resolves a trusted OS `git` binary (`git.exe` on Windows, `/usr/bin/git` or
/// `/bin/git` on Unix), refusing `.cmd`/`.bat` shims and executables inside
/// CWD, temp directories, or `repo_root`.
pub fn resolve_trusted_git(repo_root: Option<&Path>) -> Result<PathBuf, GitUnionError> {
    let untrusted = collect_untrusted_roots(repo_root);
    #[cfg(windows)]
    {
        let bases = [
            Some(PathBuf::from(r"C:\Program Files\Git")),
            Some(PathBuf::from(r"C:\Program Files (x86)\Git")),
            env::var_os("ProgramFiles").map(|v| PathBuf::from(v).join("Git")),
            env::var_os("ProgramFiles(x86)").map(|v| PathBuf::from(v).join("Git")),
            env::var_os("LOCALAPPDATA").map(|v| PathBuf::from(v).join(r"Programs\Git")),
            env::var_os("USERPROFILE").map(|v| PathBuf::from(v).join(r"scoop\apps\git\current")),
            env::var_os("SCOOP").map(|v| PathBuf::from(v).join(r"apps\git\current")),
        ];
        for base in bases.into_iter().flatten() {
            for sub in [r"cmd\git.exe", r"bin\git.exe"] {
                let cand = base.join(sub);
                if is_trusted_git_candidate(&cand, &untrusted) {
                    return Ok(cand);
                }
            }
        }
    }
    #[cfg(not(windows))]
    for p in [
        "/usr/bin/git",
        "/bin/git",
        "/usr/local/bin/git",
        "/opt/homebrew/bin/git",
        "/opt/local/bin/git",
    ] {
        let cand = PathBuf::from(p);
        if is_trusted_git_candidate(&cand, &untrusted) {
            return Ok(cand);
        }
    }
    if let Some(path_var) = env::var_os("PATH") {
        let bin = if cfg!(windows) { "git.exe" } else { "git" };
        for dir in env::split_paths(&path_var).filter(|d| d.is_absolute()) {
            let cand = dir.join(bin);
            if is_trusted_git_candidate(&cand, &untrusted) {
                return Ok(cand);
            }
        }
    }
    Err(GitUnionError::SpawnFailed {
        message: "trusted git executable not found".to_string(),
    })
}

fn run_git_ls_files(
    git_bin: &Path,
    repo_root: &Path,
    args: &[&str],
) -> Result<Vec<u8>, GitUnionError> {
    let mut cmd = Command::new(git_bin);
    cmd.args(["-c", "core.fsmonitor=false"]);
    #[cfg(windows)]
    if let Some(autocrlf_arg) = windows_system_autocrlf_arg(git_bin, repo_root) {
        cmd.args(["-c", &autocrlf_arg]);
    }
    cmd.args(args).current_dir(repo_root);
    for (k, _) in env::vars_os() {
        if k.to_string_lossy().to_ascii_uppercase().starts_with("GIT_") {
            cmd.env_remove(&k);
        }
    }
    let null_dev = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let output = cmd
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", null_dev)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| GitUnionError::SpawnFailed {
            message: e.to_string(),
        })?;
    if !output.status.success() {
        return Err(GitUnionError::SubprocessFailed {
            command: format!("git {}", args.join(" ")),
            exit_code: output.status.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    Ok(output.stdout)
}

fn join_safe_rel(root: &Path, rel: &str) -> Option<PathBuf> {
    if rel.is_empty() || rel.contains('\0') || rel.starts_with('/') {
        return None;
    }
    let mut joined = root.to_path_buf();
    for seg in rel.split('/') {
        let mut comps = Path::new(seg).components();
        match (comps.next(), comps.next()) {
            (Some(Component::Normal(os)), None) => joined.push(os),
            _ => return None,
        }
    }
    Some(joined)
}

fn is_within_root(candidate: &Path, canon_root: &Path) -> bool {
    let (cand_s, root_s) = (
        normalize_separators(candidate),
        normalize_separators(canon_root),
    );
    let root_trimmed = root_s.trim_end_matches('/');
    let (c, r) = if cfg!(windows) {
        (
            cand_s.to_ascii_lowercase(),
            root_trimmed.to_ascii_lowercase(),
        )
    } else {
        (cand_s, root_trimmed.to_string())
    };
    c == r || c.strip_prefix(&r).is_some_and(|rest| rest.starts_with('/'))
}

fn is_reparse_dir(meta: &fs::Metadata) -> bool {
    meta.file_type().is_dir() && is_reparse_point(meta)
}

fn has_symlink_ancestor(canon_root: &Path, rel: &str) -> bool {
    let mut cur = canon_root.to_path_buf();
    let mut segs = rel.split('/').peekable();
    while let Some(seg) = segs.next() {
        if segs.peek().is_none() {
            break;
        }
        cur.push(seg);
        if fs::symlink_metadata(&cur)
            .is_ok_and(|m| m.file_type().is_symlink() || is_reparse_dir(&m))
        {
            return true;
        }
    }
    false
}

fn classify_symlink(
    rel: &str,
    canon_target: io::Result<PathBuf>,
    canon_root: &Path,
    symlink_escapes: &mut Vec<String>,
    skipped_entries: &mut Vec<String>,
) {
    let escaped = canon_target
        .map(|t| !is_within_root(&strip_verbatim_prefix(&t), canon_root))
        .unwrap_or(true);
    if escaped {
        symlink_escapes.push(rel.to_string());
        skipped_entries.push(rel.to_string());
    } else {
        skipped_entries.push(format!("{rel} (in_repo_symlink)"));
    }
}

/// Collects the Law G4 exact working-tree file denominator for `repo_root`.
pub fn collect_git_union(repo_root: &Path) -> Result<GitUnionResult, GitUnionError> {
    collect_git_union_with_home_override(repo_root, false)
}

/// Collects the Law G4 exact working-tree file denominator with `allow_home_root`.
pub fn collect_git_union_with_home_override(
    repo_root: &Path,
    allow_home_root: bool,
) -> Result<GitUnionResult, GitUnionError> {
    let validated =
        validate_root_path(repo_root, allow_home_root).map_err(GitUnionError::InvalidRoot)?;
    let canon_root = fs::canonicalize(&validated)
        .map(|p| strip_verbatim_prefix(&p))
        .unwrap_or(validated);
    let git_bin = resolve_trusted_git(Some(&canon_root))?;
    let run = |args: &[&str]| run_git_ls_files(&git_bin, &canon_root, args);
    #[rustfmt::skip]
    let union_z = run(&["--no-optional-locks", "ls-files", "--cached", "--others", "--exclude-standard", "-z"])?;
    let deleted_z = run(&["--no-optional-locks", "ls-files", "--deleted", "-z"])?;
    let stage_z = run(&[
        "--no-optional-locks",
        "ls-files",
        "--cached",
        "--stage",
        "-z",
    ])?;
    let staged_symlinks = parse_staged_symlinks(&stage_z);
    let (candidates, mut skipped_entries) = compute_union_paths(&union_z, &deleted_z);
    let (mut files, mut symlink_escapes) = (Vec::with_capacity(candidates.len()), Vec::new());

    for rel in candidates {
        let Some(full) = join_safe_rel(&canon_root, &rel) else {
            skipped_entries.push(rel);
            continue;
        };
        let anc_link = has_symlink_ancestor(&canon_root, &rel);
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
        if anc_link
            || sym_meta
                .as_ref()
                .is_some_and(|m| m.file_type().is_symlink() || is_reparse_dir(m))
        {
            classify_symlink(
                &rel,
                fs::canonicalize(&full),
                &canon_root,
                &mut symlink_escapes,
                &mut skipped_entries,
            );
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_in_repo_and_escaping_symlinks() {
        let r = Path::new("/tmp/repo");
        let (mut esc, mut skip) = (Vec::new(), Vec::new());
        classify_symlink("a.rs", Ok(r.join("b")), r, &mut esc, &mut skip);
        classify_symlink("c.rs", Ok(PathBuf::from("/etc/x")), r, &mut esc, &mut skip);
        assert_eq!((esc, skip.len()), (vec!["c.rs".to_string()], 2));
    }
}
