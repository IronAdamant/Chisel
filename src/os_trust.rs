//! OS account profile resolution, symlink/reparse-free signers inspection, and
//! fixed-path system `ssh-keygen` discovery for out-of-band Sigillum trust.
//!
//! Never trusts `USERPROFILE`, `HOME`, or `PATH` environment variables:
//! - On Windows, queries `GetUserProfileDirectoryW` on the current process token
//!   and `GetSystemDirectoryW` for `System32\OpenSSH\ssh-keygen.exe`.
//! - On Unix, queries `getpwuid_r` (with `HOME` temporarily removed under a mutex)
//!   and locates root-owned system `ssh-keygen`.
//! - Refuses symbolic links and Windows NTFS reparse points / junctions on `home`
//!   itself and every segment down to `.config/sigillum/allowed_signers`.

use crate::allowlist::AllowlistError;
use crate::velum::root::{normalize_separators, strip_verbatim_prefix};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

/// Relative path segments under `<os-home>` for the shared human trust anchor.
pub const SIGNERS_REL_PARTS: &[&str] = &[".config", "sigillum", "allowed_signers"];

/// Resolve the OS account home directory without reading `USERPROFILE` or `HOME`.
pub fn os_home_dir() -> Option<PathBuf> {
    let dir = os_home_dir_inner()?;
    if dir.is_absolute() {
        Some(strip_verbatim_prefix(&dir))
    } else {
        None
    }
}

/// True when `meta` is a symbolic link or (on Windows) any NTFS reparse point
/// (directory junction, mount point, or symlink).
pub(crate) fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Inspect `<os-home>/.config/sigillum/allowed_signers`, verifying that `<os-home>`,
/// `.config`, `.config/sigillum`, and `allowed_signers` are all non-symlink /
/// non-reparse paths and that `allowed_signers` is a readable regular file.
pub fn inspect_user_signers() -> Result<PathBuf, AllowlistError> {
    let home = os_home_dir().ok_or_else(|| {
        AllowlistError::new(
            "signers_missing",
            "cannot resolve OS account home directory for .config/sigillum/allowed_signers",
        )
    })?;
    inspect_signers_under(&home)
}

/// Deterministic core of [`inspect_user_signers`] operating under a caller-provided
/// `home` directory (used by unit/integration tests to verify ancestor symlink and
/// NTFS junction rejection without touching the real user profile).
pub fn inspect_signers_under(home: &Path) -> Result<PathBuf, AllowlistError> {
    let home_plain = strip_verbatim_prefix(home);
    match fs::symlink_metadata(&home_plain) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(AllowlistError::new(
                "signers_missing",
                format!(
                    "OS account home '{}' does not exist for allowed_signers",
                    home_plain.display()
                ),
            ));
        }
        Err(e) => {
            return Err(AllowlistError::new(
                "signers_invalid",
                format!("cannot stat home '{}': {e}", home_plain.display()),
            ));
        }
        Ok(meta) if is_symlink_or_reparse(&meta) => {
            return Err(AllowlistError::new(
                "signers_invalid",
                format!(
                    "home directory '{}' is a symlink or reparse point; refusing to follow it",
                    home_plain.display()
                ),
            ));
        }
        Ok(meta) if !meta.is_dir() => {
            return Err(AllowlistError::new(
                "signers_invalid",
                format!("home '{}' is not a directory", home_plain.display()),
            ));
        }
        Ok(_) => {}
    }

    let mut cur = home_plain;
    for (idx, part) in SIGNERS_REL_PARTS.iter().enumerate() {
        cur.push(part);
        let is_last = idx + 1 == SIGNERS_REL_PARTS.len();
        match fs::symlink_metadata(&cur) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(AllowlistError::new(
                    "signers_missing",
                    format!(
                        "trusted signers file missing at '{}' (never create from agent workspace)",
                        cur.display()
                    ),
                ));
            }
            Err(e) => {
                return Err(AllowlistError::new(
                    "signers_invalid",
                    format!("cannot stat '{}': {e}", cur.display()),
                ));
            }
            Ok(meta) if is_symlink_or_reparse(&meta) => {
                return Err(AllowlistError::new(
                    "signers_invalid",
                    format!(
                        "'{}' is a symlink or reparse point; refusing to follow it for allowed_signers",
                        cur.display()
                    ),
                ));
            }
            Ok(meta) if !is_last && !meta.is_dir() => {
                return Err(AllowlistError::new(
                    "signers_invalid",
                    format!("'{}' is not a directory", cur.display()),
                ));
            }
            Ok(meta) if is_last && !meta.is_file() => {
                return Err(AllowlistError::new(
                    "signers_invalid",
                    "allowed_signers must be a regular file",
                ));
            }
            Ok(_) => {}
        }
    }
    fs::File::open(&cur).map_err(|e| {
        AllowlistError::new(
            "signers_invalid",
            format!("cannot read allowed_signers '{}': {e}", cur.display()),
        )
    })?;
    Ok(cur)
}

/// Inspect an explicit test-only signers file path, checking every ancestor and leaf
/// for symlinks or NTFS reparse points.
pub fn inspect_explicit_signers(path: &Path) -> Result<PathBuf, AllowlistError> {
    let plain = strip_verbatim_prefix(path);
    let mut cur = PathBuf::new();
    for comp in plain.components() {
        match comp {
            Component::Prefix(_) | Component::RootDir => cur.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(AllowlistError::new(
                    "signers_invalid",
                    "allowed_signers path must not contain '..'",
                ));
            }
            Component::Normal(seg) => {
                cur.push(seg);
                #[cfg(target_os = "macos")]
                if matches!(cur.to_str(), Some("/var" | "/tmp" | "/etc")) {
                    continue;
                }
                match fs::symlink_metadata(&cur) {
                    Ok(meta) if is_symlink_or_reparse(&meta) => {
                        return Err(AllowlistError::new(
                            "signers_invalid",
                            format!(
                                "'{}' is a symlink or reparse point; refusing to follow it",
                                cur.display()
                            ),
                        ));
                    }
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        return Err(AllowlistError::new(
                            "signers_missing",
                            format!("allowed_signers not found at '{}'", plain.display()),
                        ));
                    }
                    Err(e) => {
                        return Err(AllowlistError::new(
                            "signers_invalid",
                            format!("cannot stat '{}': {e}", cur.display()),
                        ));
                    }
                }
            }
        }
    }
    let meta = fs::symlink_metadata(&plain).map_err(|e| {
        AllowlistError::new(
            "signers_missing",
            format!("cannot stat allowed_signers '{}': {e}", plain.display()),
        )
    })?;
    if is_symlink_or_reparse(&meta) || !meta.is_file() {
        return Err(AllowlistError::new(
            "signers_invalid",
            "allowed_signers must be a regular non-symlink file",
        ));
    }
    Ok(plain)
}

/// Locate the system `ssh-keygen` binary strictly by fixed OS paths (never `PATH`).
pub fn system_ssh_keygen() -> Result<PathBuf, AllowlistError> {
    #[cfg(windows)]
    {
        if let Some(sys_dir) = windows_system_dir() {
            let mut candidates = vec![sys_dir.join("OpenSSH").join("ssh-keygen.exe")];
            if let Some(drive) = windows_drive_prefix(&sys_dir) {
                candidates.push(PathBuf::from(format!(
                    r"{drive}\Program Files\Git\usr\bin\ssh-keygen.exe"
                )));
            }
            if let Some(found) = candidates.into_iter().find(|p| is_regular_non_reparse(p)) {
                return Ok(found);
            }
        }
        Err(AllowlistError::new(
            "ssh_keygen_missing",
            "system ssh-keygen.exe not found under System32\\OpenSSH or Program Files\\Git",
        ))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        const CANDIDATES: &[&str] = &[
            "/usr/bin/ssh-keygen",
            "/bin/ssh-keygen",
            "/usr/local/bin/ssh-keygen",
            "/opt/homebrew/bin/ssh-keygen",
            "/run/current-system/sw/bin/ssh-keygen",
        ];
        for cand in CANDIDATES {
            let path = Path::new(cand);
            if let Ok(meta) = fs::metadata(path) {
                if meta.is_file()
                    && meta.uid() == 0
                    && (meta.mode() & 0o022) == 0
                    && (meta.mode() & 0o111) != 0
                {
                    return Ok(path.to_path_buf());
                }
            }
        }
        Err(AllowlistError::new(
            "ssh_keygen_missing",
            "system ssh-keygen not found at fixed OS paths",
        ))
    }
    #[cfg(not(any(windows, unix)))]
    {
        Err(AllowlistError::new(
            "ssh_keygen_missing",
            "system ssh-keygen unsupported on this platform",
        ))
    }
}

/// Build a `Command` for `verifier` with a cleared environment (plus OS-derived
/// `SystemRoot` and `ProgramData` on Windows so System32 `ssh-keygen.exe` starts).
pub fn verifier_command(verifier: &Path) -> Command {
    let mut cmd = Command::new(strip_verbatim_prefix(verifier));
    cmd.env_clear();
    #[cfg(windows)]
    {
        if let Some((system_root, program_data)) = windows_system_env() {
            cmd.env("SystemRoot", system_root)
                .env("ProgramData", program_data);
        }
    }
    cmd
}

/// Resolve the trusted OS `git` executable from fixed OS install paths first, falling back
/// to `PATH` ONLY for absolute dirs outside CWD/temp and strictly matching `git.exe` (Windows,
/// never `.cmd`/`.bat`) or `git` (Unix).
pub fn trusted_git_executable() -> Result<PathBuf, String> {
    #[cfg(windows)]
    {
        let drive = windows_system_dir().and_then(|d| windows_drive_prefix(&d));
        let fixed_sys = drive.into_iter().flat_map(|drv| {
            [
                r"Program Files\Git\cmd\git.exe",
                r"Program Files\Git\bin\git.exe",
                r"Program Files (x86)\Git\cmd\git.exe",
                r"Program Files (x86)\Git\bin\git.exe",
            ]
            .into_iter()
            .map(move |r| PathBuf::from(format!(r"{drv}\{r}")))
        });
        let fixed_home = os_home_dir().into_iter().flat_map(|h| {
            [
                h.join(r"scoop\apps\git\current\cmd\git.exe"),
                h.join(r"AppData\Local\Programs\Git\cmd\git.exe"),
            ]
        });
        if let Some(found) = fixed_sys
            .chain(fixed_home)
            .find(|p| is_regular_non_reparse(p))
        {
            return Ok(found);
        }
    }
    #[cfg(unix)]
    for (cand, root_only) in [
        ("/usr/bin/git", true),
        ("/bin/git", true),
        ("/usr/local/bin/git", false),
        ("/opt/homebrew/bin/git", false),
        ("/run/current-system/sw/bin/git", false),
    ] {
        let p = Path::new(cand);
        if is_trusted_unix_git(p, root_only) {
            return Ok(p.to_path_buf());
        }
    }
    let path_dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let mut excluded: Vec<PathBuf> = std::env::current_dir().into_iter().collect();
    excluded.push(std::env::temp_dir());
    #[cfg(unix)]
    excluded.push(PathBuf::from("/tmp"));
    resolve_git_in_path_list(&path_dirs, &excluded).ok_or_else(|| {
        "trusted system git executable not found in fixed OS paths or safe PATH".into()
    })
}

/// Resolve a trusted `git` binary from `dirs`, rejecting relative dirs, entries inside
/// `excluded` (CWD/temp), symlinks/reparse points, and `.cmd`/`.bat` wrappers on Windows.
pub fn resolve_git_in_path_list(dirs: &[PathBuf], excluded: &[PathBuf]) -> Option<PathBuf> {
    let ex_norms: Vec<String> = excluded
        .iter()
        .flat_map(|d| {
            std::iter::once(norm_cmp_path(&strip_verbatim_prefix(d))).chain(
                fs::canonicalize(d)
                    .ok()
                    .map(|c| norm_cmp_path(&strip_verbatim_prefix(&c))),
            )
        })
        .filter(|s| !s.is_empty())
        .collect();
    let bin_name = if cfg!(windows) { "git.exe" } else { "git" };
    for dir in dirs {
        if !dir.is_absolute() || path_in_norm_set(dir, &ex_norms) {
            continue;
        }
        let cand = dir.join(bin_name);
        if path_in_norm_set(&cand, &ex_norms) {
            continue;
        }
        #[cfg(windows)]
        let ok = is_regular_non_reparse(&cand);
        #[cfg(unix)]
        let ok = is_trusted_unix_git(&cand, false);
        #[cfg(not(any(windows, unix)))]
        let ok = false;
        if ok {
            return Some(strip_verbatim_prefix(&cand));
        }
    }
    None
}

/// Return [`trusted_git_executable`] or a non-existent absolute sentinel path so
/// `Command::new` fails closed instead of searching `PATH` for `git.cmd`/`git.bat`.
pub fn trusted_git_path_or_sentinel() -> PathBuf {
    trusted_git_executable().unwrap_or_else(|_| {
        PathBuf::from(if cfg!(windows) {
            r"C:\__chisel_missing_trusted_git__\git.exe"
        } else {
            "/__chisel_missing_trusted_git__/git"
        })
    })
}

fn norm_cmp_path(path: &Path) -> String {
    let norm = normalize_separators(path).trim_end_matches('/').to_string();
    if cfg!(windows) {
        norm.to_ascii_lowercase()
    } else {
        norm
    }
}

fn path_in_norm_set(path: &Path, excluded: &[String]) -> bool {
    let raw = norm_cmp_path(&strip_verbatim_prefix(path));
    let canon = fs::canonicalize(path)
        .ok()
        .map(|c| norm_cmp_path(&strip_verbatim_prefix(&c)));
    std::iter::once(raw).chain(canon).any(|cand| {
        excluded
            .iter()
            .any(|ex| cand == *ex || cand.starts_with(&format!("{ex}/")))
    })
}

#[cfg(unix)]
fn is_trusted_unix_git(path: &Path, require_root: bool) -> bool {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).is_ok_and(|m| {
        m.is_file()
            && (m.mode() & 0o111) != 0
            && (m.mode() & 0o002) == 0
            && (!require_root || (m.uid() == 0 && (m.mode() & 0o022) == 0))
    })
}

#[cfg(windows)]
fn is_regular_non_reparse(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| !is_symlink_or_reparse(&m) && m.is_file())
        .unwrap_or(false)
}

#[cfg(windows)]
fn windows_drive_prefix(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    let bytes = text.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        Some(format!("{}:", bytes[0] as char))
    } else {
        None
    }
}

#[cfg(windows)]
fn windows_system_dir() -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemDirectoryW(lp_buffer: *mut u16, u_size: u32) -> u32;
    }

    let mut buf = vec![0u16; 260];
    // SAFETY: `buf` is a writable UTF-16 buffer of `buf.len()` code units.
    let mut len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) };
    if len == 0 {
        return None;
    }
    if (len as usize) >= buf.len() {
        buf.resize(len as usize + 1, 0);
        // SAFETY: `buf` was resized to hold the required length reported by Windows.
        len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) };
        if len == 0 || (len as usize) >= buf.len() {
            return None;
        }
    }
    Some(PathBuf::from(OsString::from_wide(&buf[..len as usize])))
}

#[cfg(windows)]
fn windows_system_env() -> Option<(PathBuf, PathBuf)> {
    let sys_dir = windows_system_dir()?;
    let system_root = sys_dir.parent()?.to_path_buf();
    let drive = windows_drive_prefix(&sys_dir)?;
    let program_data = PathBuf::from(format!(r"{drive}\ProgramData"));
    Some((system_root, program_data))
}

#[cfg(windows)]
fn os_home_dir_inner() -> Option<PathBuf> {
    use std::ffi::{c_void, OsString};
    use std::os::windows::ffi::OsStringExt;

    const TOKEN_QUERY: u32 = 0x0008;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(
            process_handle: *mut c_void,
            desired_access: u32,
            token_handle: *mut *mut c_void,
        ) -> i32;
    }
    #[link(name = "userenv")]
    extern "system" {
        fn GetUserProfileDirectoryW(
            token: *mut c_void,
            profile_dir: *mut u16,
            size: *mut u32,
        ) -> i32;
    }

    let mut token: *mut c_void = std::ptr::null_mut();
    // SAFETY: `GetCurrentProcess()` returns the current process pseudo-handle and
    // `token` receives the opened process token handle.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0
        || token.is_null()
    {
        return None;
    }

    struct TokenGuard(*mut c_void);
    impl Drop for TokenGuard {
        fn drop(&mut self) {
            // SAFETY: `self.0` was opened by `OpenProcessToken`.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
    let _guard = TokenGuard(token);

    let mut size: u32 = 0;
    // SAFETY: Passing NULL with `size = 0` queries the required buffer length.
    unsafe {
        GetUserProfileDirectoryW(token, std::ptr::null_mut(), &mut size);
    }
    if size == 0 {
        return None;
    }
    let mut buf = vec![0u16; size as usize];
    // SAFETY: `buf` has length `size` UTF-16 code units.
    if unsafe { GetUserProfileDirectoryW(token, buf.as_mut_ptr(), &mut size) } == 0 {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    if end == 0 {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(&buf[..end])))
}

#[cfg(unix)]
fn os_home_dir_inner() -> Option<PathBuf> {
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let saved = std::env::var_os("HOME");
    std::env::remove_var("HOME");
    #[allow(
        deprecated,
        reason = "std::env::home_dir queries getpwuid_r when HOME is unset without platform-specific struct passwd"
    )]
    let home = std::env::home_dir();
    if let Some(val) = saved {
        std::env::set_var("HOME", val);
    }
    home
}

#[cfg(not(any(windows, unix)))]
fn os_home_dir_inner() -> Option<PathBuf> {
    None
}
