//! Rule matchers for Law G1 `RunnerGate` and Law G4 shadow-copy build script detection.
//!
//! Separated from `runner_gate.rs` to keep each module focused and `<500` executable LOC.
//! Matches default-off opt-in offline audit gate toggles (while preserving genuinely slow
//! optional fuzz/cloud-E2E/soak lanes), CLI waiver backdoors, and build scripts that
//! shadow-copy & patch tracked source trees into staging/build/dist directories.

/// Returns `true` when `rel_path` (normalized to `/`) is a canonical test/deploy/check/CI/build runner.
pub fn is_canonical_runner(rel_path: &str) -> bool {
    let norm = rel_path.replace('\\', "/");
    let lower = norm.to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or(lower.as_str());

    if matches!(base, "justfile" | "makefile" | "gnumakefile") {
        return true;
    }
    if let Some((stem, ext)) = base.rsplit_once('.') {
        if matches!(
            stem,
            "build"
                | "verify"
                | "check"
                | "test"
                | "ci"
                | "audit"
                | "lint"
                | "gate"
                | "deploy"
                | "release"
        ) && matches!(
            ext,
            "sh" | "bash" | "zsh" | "ps1" | "py" | "cmd" | "bat" | "mk"
        ) {
            return true;
        }
    }
    if base.starts_with("test-")
        || base.starts_with("deploy-")
        || base.starts_with("check-")
        || base.starts_with("build-")
        || base.starts_with("ci-")
        || base.starts_with("release-")
        || base.starts_with("package-")
        || base.starts_with("verify-")
        || base.starts_with("audit-")
        || base.starts_with("gate-")
        || base.starts_with("lint-")
        || base.starts_with("qa-")
    {
        return true;
    }
    if lower.starts_with(".github/workflows/")
        && (lower.ends_with(".yml") || lower.ends_with(".yaml"))
    {
        return true;
    }
    for dir in [
        "scripts/tests/",
        "scripts/deploy/",
        "scripts/ci/",
        "scripts/build/",
        "scripts/release/",
        "scripts/package/",
        "scripts/verify/",
        "scripts/audit/",
        "scripts/gates/",
        "scripts/qa/",
    ] {
        if lower.starts_with(dir) || lower.contains(&format!("/{dir}")) {
            return true;
        }
    }
    if (lower.starts_with("scripts/") || lower.contains("/scripts/"))
        && matches!(
            base.rsplit_once('.').map(|(_, ext)| ext),
            Some("sh" | "bash" | "zsh" | "ps1" | "py" | "cmd" | "bat" | "mk")
        )
    {
        return true;
    }
    false
}

/// Returns `true` when the surrounding window is strictly a genuinely slow optional lane
/// (multi-minute fuzzing, cloud E2E, soak, nightly) and does NOT wrap an offline audit tool.
pub fn is_slow_lane_context(window_lower: &str) -> bool {
    const SLOW_MARKERS: [&str; 9] = [
        "cargo-fuzz",
        "cargo fuzz",
        "fuzz",
        "cloud-e2e",
        "cloud_e2e",
        "live-cloud",
        "soak",
        "benchmark",
        "nightly",
    ];
    const OFFLINE_AUDIT_MARKERS: [&str; 17] = [
        "ast-grep",
        "gitleaks",
        "clippy",
        "semgrep",
        "shellcheck",
        "ruff",
        "eslint",
        "clang-tidy",
        "sigillum",
        "chisel",
        "deep_audit",
        "deep-audit",
        "enable_audit",
        "enable-audit",
        "run_audit",
        "run-audit",
        "strict",
    ];
    let has_slow = SLOW_MARKERS.iter().any(|m| window_lower.contains(m));
    let has_offline = OFFLINE_AUDIT_MARKERS
        .iter()
        .any(|m| window_lower.contains(m));
    has_slow && !has_offline
}

const AUDIT_TOGGLE_VARS: [&str; 7] = [
    "with_deep_audit",
    "withdeepaudit",
    "enable_audit",
    "enableaudit",
    "strict",
    "run_audit",
    "runaudit",
];
const OFF_VALS: [&str; 5] = ["0", "false", "$false", "no", "off"];

fn starts_with_off_value(raw: &str) -> bool {
    let clean = raw.trim_start().trim_start_matches(['"', '\'']);
    for off in OFF_VALS {
        if let Some(after) = clean.strip_prefix(off) {
            let boundary = !after
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_');
            if boundary {
                return true;
            }
        }
    }
    false
}

/// Detect shell/POSIX/cmd/PowerShell/Makefile/justfile default-off assignments to explicit
/// offline-audit variables (`WITH_DEEP_AUDIT`, `ENABLE_AUDIT`, `STRICT`, `RUN_AUDIT`):
/// `VAR=0`, `set VAR=0`, `export VAR=0`, `local VAR=0`, `env VAR=false`, `VAR ?= 0`,
/// `export VAR := "0"`, `${VAR:-0}`, `${VAR-0}`, `Set-Item Env:VAR 0`,
/// `[Environment]::SetEnvironmentVariable("VAR", "0")`, and `setx VAR 0`.
fn has_default_off_env_assignment(lower: &str) -> bool {
    const OPS: [&str; 5] = [":-", ":=", "?=", "-", "="];
    let bytes = lower.as_bytes();
    for var in AUDIT_TOGGLE_VARS {
        let mut from = 0;
        while let Some(rel) = lower[from..].find(var) {
            let pos = from + rel;
            let after_var = pos + var.len();
            from = after_var;
            let before_ok =
                pos == 0 || (!bytes[pos - 1].is_ascii_alphanumeric() && bytes[pos - 1] != b'_');
            if !before_ok {
                continue;
            }
            let after_raw = &lower[after_var..];
            if after_raw
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                continue;
            }
            // Assignment / default operators (`?=`, `:=`, `:-`, `-` inside `${...}`, `=`).
            let rest = after_raw.trim_start();
            for op in OPS {
                let Some(val_part) = rest.strip_prefix(op) else {
                    continue;
                };
                if op == "=" && val_part.starts_with('=') {
                    continue;
                }
                if op == "-" {
                    // Only match POSIX `${VAR-0}`, not subtraction `STRICT - 0`.
                    let is_param_exp =
                        pos > 0 && bytes[pos - 1] == b'{' && rest.len() == after_raw.len();
                    if !is_param_exp {
                        continue;
                    }
                }
                if starts_with_off_value(val_part) {
                    return true;
                }
            }
            // PowerShell `Set-Item Env:VAR 0` / `Set-Item -Path Env:VAR -Value 0` / `New-Item Env:VAR`.
            let before_trimmed = lower[..pos].trim_end();
            if before_trimmed.ends_with("env:") || before_trimmed.ends_with("env:\\") {
                let mut val_rest = after_raw.trim_start_matches(['"', '\'']).trim_start();
                if let Some(after_flag) = val_rest.strip_prefix("-value") {
                    if !after_flag
                        .bytes()
                        .next()
                        .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
                    {
                        val_rest = after_flag.trim_start().trim_start_matches(':').trim_start();
                    }
                }
                if starts_with_off_value(val_rest) {
                    return true;
                }
            }
            // .NET `[Environment]::SetEnvironmentVariable("VAR", "0")`.
            if lower.contains("setenvironmentvariable") {
                if let Some((_, after_comma)) = after_raw.split_once(',') {
                    if starts_with_off_value(after_comma) {
                        return true;
                    }
                }
            }
            // Windows `setx VAR 0`.
            if before_trimmed.ends_with("setx")
                && after_raw.starts_with(|c: char| c.is_ascii_whitespace())
                && starts_with_off_value(after_raw)
            {
                return true;
            }
        }
    }
    false
}

/// Detect default-off opt-in toggles hiding offline audit/lint/security gates.
pub fn contains_default_off_toggle(line: &str, window_lower: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    let compact: String = lower.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    // Explicit offline-audit/strict variables defaulting off are NEVER excused by slow-lane keywords.
    if has_default_off_env_assignment(&lower) {
        return true;
    }
    if is_slow_lane_context(window_lower) {
        return false;
    }
    // Shell / PowerShell opt-in switches wrapping offline audit gates.
    for flag in ["--with-deep-audit", "--strict", "--full"] {
        if let Some(pos) = lower.find(flag) {
            let after = lower.as_bytes().get(pos + flag.len()).copied();
            let boundary = !after.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'-');
            if !boundary {
                continue;
            }
            let is_toggle = lower.contains("if ")
                || lower.contains("case ")
                || lower.contains("elif ")
                || lower.contains("switch")
                || lower.contains("= 1")
                || lower.contains("== ")
                || lower.contains(") ")
                || lower.contains("|");
            if is_toggle || flag == "--with-deep-audit" {
                return true;
            }
        }
    }
    for ps_switch in ["[switch]$withdeepaudit", "[switch]$strict", "[switch]$full"] {
        if compact.contains(ps_switch) {
            return true;
        }
    }
    false
}

/// Detect CLI waiver backdoors (`--skip-*`, `--no-strict`, `--inline-suppr`, `--no-verify`, `--no-gpg-sign`).
pub fn find_cli_waiver(line: &str) -> Option<&'static str> {
    let lower = line.to_ascii_lowercase();
    for exact in [
        "--no-strict",
        "--inline-suppr",
        "--no-verify",
        "--no-gpg-sign",
    ] {
        if let Some(pos) = lower.find(exact) {
            let before = pos
                .checked_sub(1)
                .and_then(|i| lower.as_bytes().get(i))
                .copied();
            let after = lower.as_bytes().get(pos + exact.len()).copied();
            let b_ok = !before.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
            let a_ok = !after.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
            if b_ok && a_ok {
                return Some(exact);
            }
        }
    }
    let bytes = lower.as_bytes();
    let mut from = 0usize;
    while let Some(rel) = lower[from..].find("--skip-") {
        let pos = from + rel;
        let before = pos.checked_sub(1).and_then(|i| bytes.get(i)).copied();
        let b_ok = !before.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        let after = bytes.get(pos + 7).copied();
        if b_ok && after.is_some_and(|b| b.is_ascii_alphabetic()) {
            return Some("--skip-*");
        }
        from = pos + 7;
    }
    None
}

/// Detect Law G4 shadow-copy + in-place patch scripts copying tracked source trees
/// (`src/`, `crates/`, `include/`, `lib/`, `pkg/`) into a staging/build/dist copy and patching them.
pub fn detect_shadow_copy_line(lines: &[&str]) -> Option<usize> {
    let mut copy_line: Option<usize> = None;
    let mut patch_seen = false;
    for (idx, line) in lines.iter().enumerate() {
        let lower = line.to_ascii_lowercase();
        let is_copy_cmd = lower.contains("cp ")
            || lower.contains("copy-item")
            || lower.contains("rsync ")
            || lower.contains("robocopy ")
            || lower.contains("xcopy ")
            || lower.contains("shutil.copytree");
        let mentions_src = ["src", "crates", "include", "lib/", "pkg/"]
            .iter()
            .any(|s| lower.contains(s));
        let non_flag_args = lower
            .split_whitespace()
            .filter(|t| !t.starts_with('-'))
            .count();
        let mentions_out = non_flag_args >= 3
            || [
                "build/", "dist/", "staging/", "out/", "tmp/", "work/", "target/", "bundle/",
                "build\"", "dist\"", " build", " dist",
            ]
            .iter()
            .any(|d| lower.contains(d));
        if is_copy_cmd && mentions_src && mentions_out && copy_line.is_none() {
            copy_line = Some(idx + 1);
        }
        let is_patch = lower.contains("sed -i")
            || lower.contains("sed --in-place")
            || lower.contains("perl -pi")
            || lower.contains("perl -i")
            || lower.contains("ruby -i")
            || lower.contains("patch ")
            || lower.contains("-replace ")
            || lower.contains("set-content")
            || lower.contains("out-file")
            || lower.contains("writealltext")
            || lower.contains("writealllines")
            || lower.contains("awk -i")
            || lower.contains("python3 -c")
            || lower.contains("python -c")
            || lower.contains("py -3 -c")
            || lower.contains("py -c")
            || lower.contains("pwsh -c")
            || lower.contains("powershell -c")
            || lower.contains("node -e");
        if is_patch {
            patch_seen = true;
        }
    }
    if patch_seen {
        copy_line
    } else {
        None
    }
}

/// Compact single-line sanitized violation excerpt capped to 160 chars.
pub fn excerpt_of(raw: &str) -> String {
    let flat: String = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(160)
        .collect();
    crate::sanitize::sanitize_untrusted_text(&flat)
}

/// Collect git-staged paths (ACMR) with symlink, NTFS junction, mode `120000`, and
/// `GIT_DIR`/`GIT_WORK_TREE` hijack protections enforced via `crate::corpus_guard`.
pub fn collect_staged_files(
    repo_root: &std::path::Path,
) -> Result<(Vec<String>, usize), (i32, String)> {
    crate::corpus_guard::collect_staged_files_checked(repo_root)
}
