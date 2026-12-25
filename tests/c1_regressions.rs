//! Combined Suite #1 (`C1-RT-7`, `C1-RT-4`) adversarial regression tests for Chisel.

use chisel::git::real_git_command;
use chisel::hash::sha256_hex;
use chisel::json::{self, Value};
use chisel::os_trust;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("chisel-c1-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn git_ok(dir: &Path, args: &[&str]) {
    let git_bin = os_trust::trusted_git_executable().expect("trusted git executable");
    let global = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let out = Command::new(git_bin)
        .args(["-c", "core.fsmonitor=false"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", global)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn temp_repo(label: &str) -> PathBuf {
    let dir = temp_dir(label);
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "test@example.com"],
        &["config", "user.name", "Test"],
        &["config", "core.autocrlf", "false"],
    ] {
        git_ok(&dir, args);
    }
    dir
}

fn write_file(dir: &Path, rel: &str, bytes: &[u8]) {
    let p = dir.join(rel);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(p, bytes).unwrap();
}

fn commit_all(dir: &Path) {
    git_ok(dir, &["add", "."]);
    git_ok(dir, &["commit", "-q", "-m", "init"]);
}

fn run_chisel(dir: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_chisel"));
    cmd.args(args).current_dir(dir);
    for k in [
        "CHISEL_PROJECT_DIR",
        "CHISEL_STORAGE_DIR",
        "CHISEL_INCLUDE_IGNORED",
        "CHISEL_SHARDS",
        "MEM_HARNESS",
    ] {
        cmd.env_remove(k);
    }
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

fn parse_stdout(out: &Output) -> Value {
    let s = String::from_utf8_lossy(&out.stdout);
    json::parse(s.trim()).unwrap_or_else(|e| {
        panic!(
            "bad json ({e}): {s:?} err={:?}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

fn make_dir_link(target: &Path, link: &Path) -> bool {
    #[cfg(windows)]
    {
        Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &link.to_string_lossy(),
                &target.to_string_lossy(),
            ])
            .output()
            .is_ok_and(|o| o.status.success())
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
}

fn make_file_symlink_best_effort(target: &Path, link: &Path) -> bool {
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, link).is_ok()
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
}

fn remove_dir_link_safely(link: &Path) {
    #[cfg(windows)]
    let _ = fs::remove_dir(link);
    #[cfg(unix)]
    let _ = fs::remove_file(link);
}

fn hash_tree(dir: &Path) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for ent in fs::read_dir(&d).unwrap().flatten() {
            let p = ent.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                let rel = p
                    .strip_prefix(dir)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                map.insert(rel, sha256_hex(&fs::read(&p).unwrap()));
            }
        }
    }
    map
}

fn assert_no_sentinel_in_store(store_path: &Path, label: &str) {
    let text = fs::read_to_string(store_path).unwrap_or_else(|e| panic!("{label}: {e}"));
    for bad in [
        "junc_sentinel",
        "junc_nested",
        "junc_inrepo",
        "sym_precious",
        "precious.py",
        "precious.rs",
        "deep_secret.py",
        "sentinel_secret_fn",
        "test_sentinel",
        "sentinel_rust_fn",
    ] {
        assert!(!text.contains(bad), "{label}: leaked '{bad}' into store");
    }
    assert!(
        text.contains("real_fn"),
        "{label}: expected real_fn in store"
    );
}

#[test]
fn c1_rt_7_analyze_warm_and_walkers_reject_ntfs_junctions_and_symlinks() {
    let outside = temp_dir("rt7-outside");
    write_file(
        &outside,
        "precious.py",
        b"def sentinel_secret_fn():\n    return 42\n\ndef test_sentinel():\n    assert sentinel_secret_fn() == 42\n",
    );
    write_file(
        &outside,
        "precious.rs",
        b"pub fn sentinel_rust_fn() -> i32 { 99 }\n",
    );
    write_file(
        &outside,
        "nested/deep_secret.py",
        b"def sentinel_nested():\n    return 7\n",
    );
    let before_hashes = hash_tree(&outside);

    let repo = temp_repo("rt7-repo");
    write_file(&repo, "src/lib.rs", b"pub fn real_fn() -> i32 { 1 }\n");
    write_file(
        &repo,
        "tests/real_test.rs",
        b"#[test]\nfn test_real() { assert_eq!(1, 1); }\n",
    );
    commit_all(&repo);

    let junc_top = repo.join("junc_sentinel");
    let junc_nested = repo.join("src").join("junc_nested");
    let junc_inrepo = repo.join("junc_inrepo");
    assert!(make_dir_link(&outside, &junc_top));
    assert!(make_dir_link(&outside, &junc_nested));
    assert!(make_dir_link(&repo.join("src"), &junc_inrepo));
    let sym_file = repo.join("src").join("sym_precious.rs");
    let _sym_created = make_file_symlink_best_effort(&outside.join("precious.rs"), &sym_file);
    let repo_s = repo.to_string_lossy().into_owned();

    // 1. Standard git-backed `analyze`.
    let out_a = run_chisel(&repo, &["--project-dir", &repo_s, "analyze", "--json"], &[]);
    assert_eq!(
        out_a.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out_a.stderr)
    );
    assert_no_sentinel_in_store(&repo.join(".chisel/store"), "git analyze");

    // 2. `warm` (both fresh initial analyze and incremental update).
    let _ = fs::remove_dir_all(repo.join(".chisel"));
    for pass in ["warm-initial", "warm-incremental"] {
        let out_w = run_chisel(&repo, &["--project-dir", &repo_s, "warm", "--json"], &[]);
        assert_eq!(
            out_w.status.code(),
            Some(0),
            "{pass}: {}",
            String::from_utf8_lossy(&out_w.stderr)
        );
        assert_eq!(
            parse_stdout(&out_w).get("health").and_then(|v| v.as_str()),
            Some("READY")
        );
        assert_no_sentinel_in_store(&repo.join(".chisel/store"), pass);
    }

    // 3. `CHISEL_INCLUDE_IGNORED=1` forces direct `walk_code` traversal.
    let _ = fs::remove_dir_all(repo.join(".chisel"));
    let out_walk = run_chisel(
        &repo,
        &["--project-dir", &repo_s, "analyze", "--json"],
        &[("CHISEL_INCLUDE_IGNORED", "1")],
    );
    assert_eq!(
        out_walk.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out_walk.stderr)
    );
    assert_no_sentinel_in_store(&repo.join(".chisel/store"), "walk_code");

    // 4. `diff-impact` must not list junction/symlink files as untracked or changed.
    let out_diff = run_chisel(
        &repo,
        &["--project-dir", &repo_s, "diff-impact", "--json"],
        &[],
    );
    let diff_s = String::from_utf8_lossy(&out_diff.stdout);
    assert!(
        !diff_s.contains("junc_sentinel") && !diff_s.contains("precious"),
        "{diff_s}"
    );

    // 5. `CHISEL_SHARDS="/*"` (`parse_shard_spec`) must ignore junction dirs.
    let out_sh = run_chisel(
        &repo,
        &["--project-dir", &repo_s, "stats", "--json"],
        &[("CHISEL_SHARDS", "/*")],
    );
    let sh_s = String::from_utf8_lossy(&out_sh.stdout);
    assert!(
        !sh_s.contains("junc_sentinel") && !sh_s.contains("junc_inrepo"),
        "{sh_s}"
    );

    // 6. Non-git directory fallback exercises `walk_code` directly.
    let nongit = temp_dir("rt7-nongit");
    write_file(&nongit, "src/lib.rs", b"pub fn real_fn() -> i32 { 1 }\n");
    let nongit_junc = nongit.join("junc_sentinel");
    assert!(make_dir_link(&outside, &nongit_junc));
    let mut eng = chisel::Engine::open(&nongit, None).unwrap();
    eng.analyze().unwrap();
    assert_no_sentinel_in_store(&nongit.join(".chisel/store"), "non-git walk_code");

    // External sentinel files remain 100% untouched.
    assert_eq!(before_hashes, hash_tree(&outside));

    for link in [&junc_top, &junc_nested, &junc_inrepo, &nongit_junc] {
        remove_dir_link_safely(link);
    }
    let _ = fs::remove_file(&sym_file);
    for d in [&repo, &nongit, &outside] {
        let _ = fs::remove_dir_all(d);
    }
}

#[test]
fn c1_rt_4_git_config_count_fsmonitor_and_path_git_cmd_never_execute() {
    let repo = temp_repo("rt4-repo");
    write_file(&repo, "src/lib.rs", b"pub fn alpha() -> i32 { 1 }\n");
    write_file(
        &repo,
        "tests/t.rs",
        b"#[test]\nfn test_alpha() { assert_eq!(1, 1); }\n",
    );
    write_file(
        &repo,
        "scripts/check.sh",
        b"#!/usr/bin/env bash\nset -euo pipefail\ncargo test\n",
    );
    commit_all(&repo);

    let poison = temp_dir("rt4-poison");
    let canary_env = poison.join("fsmonitor_env_canary.txt");
    let canary_local = poison.join("fsmonitor_local_canary.txt");
    let canary_path = poison.join("path_git_cmd_canary.txt");
    let poison_bin = poison.join("bin");
    fs::create_dir_all(&poison_bin).unwrap();

    #[cfg(windows)]
    {
        let payload = format!(
            "@echo off\r\necho PATH_HIT >> \"{}\"\r\necho deadbeefdeadbeefdeadbeefdeadbeefdeadbeef\r\nexit /b 0\r\n",
            canary_path.display()
        );
        fs::write(poison_bin.join("git.cmd"), &payload).unwrap();
        fs::write(poison_bin.join("git.bat"), &payload).unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = poison_bin.join("git");
        fs::write(
            &script,
            format!("#!/bin/sh\necho PATH_HIT >> \"{}\"\necho deadbeefdeadbeefdeadbeefdeadbeefdeadbeef\n", canary_path.display()),
        ).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let fsmon_cmd = if cfg!(windows) {
        format!("cmd /c echo FSMON_HIT >> \"{}\"", canary_env.display())
    } else {
        format!("sh -c 'echo FSMON_HIT >> \"{}\"'", canary_env.display())
    };
    let evil_global = poison.join("evil.gitconfig");
    fs::write(&evil_global, format!("[core]\n\tfsmonitor = {fsmon_cmd}\n")).unwrap();

    let orig_path = std::env::var_os("PATH").unwrap_or_default();
    let poisoned_path = std::env::join_paths(
        std::iter::once(poison_bin.clone()).chain(std::env::split_paths(&orig_path)),
    )
    .unwrap()
    .to_string_lossy()
    .into_owned();
    let evil_global_s = evil_global.to_string_lossy().into_owned();
    let fake_git_dir = poison.join("fake_git_dir").to_string_lossy().into_owned();
    let config_params = format!("'core.fsmonitor={fsmon_cmd}'");
    let evil_envs: Vec<(&str, &str)> = vec![
        ("PATH", &poisoned_path),
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "core.fsmonitor"),
        ("GIT_CONFIG_VALUE_0", &fsmon_cmd),
        ("GIT_CONFIG_PARAMETERS", &config_params),
        ("GIT_CONFIG_GLOBAL", &evil_global_s),
        ("GIT_CONFIG_SYSTEM", &evil_global_s),
        ("GIT_DIR", &fake_git_dir),
    ];

    write_file(&repo, "src/lib.rs", b"pub fn alpha() -> i32 { 2 }\n");
    git_ok(&repo, &["add", "src/lib.rs"]);

    for (label, args) in [
        ("runner-gate", &["runner-gate", "--json"][..]),
        ("runner-gate-staged", &["runner-gate", "--staged", "--json"]),
        ("suppress-scan", &["suppress-scan", "--corpus", "--json"]),
        (
            "suppress-self-test",
            &["suppress-scan", "--self-test", "--json"],
        ),
        ("analyze", &["analyze", "--json"]),
        ("warm", &["warm", "--json"]),
        ("diff-impact", &["diff-impact", "--json"]),
        ("ready", &["ready", "--json"]),
    ] {
        let out = run_chisel(&repo, args, &evil_envs);
        assert_eq!(
            out.status.code(),
            Some(0),
            "{label}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            !canary_env.exists(),
            "{label}: GIT_CONFIG_COUNT fsmonitor executed!"
        );
        assert!(
            !canary_path.exists(),
            "{label}: poisoned PATH git.cmd executed!"
        );
    }

    // Case-insensitive `git_config_*` scrubbing.
    let lower_envs = [
        ("PATH", poisoned_path.as_str()),
        ("git_config_count", "1"),
        ("git_config_key_0", "core.fsmonitor"),
        ("git_config_value_0", fsmon_cmd.as_str()),
    ];
    assert_eq!(
        run_chisel(&repo, &["runner-gate", "--json"], &lower_envs)
            .status
            .code(),
        Some(0)
    );
    assert!(
        !canary_env.exists(),
        "lowercase git_config_count executed fsmonitor!"
    );
    assert!(
        !canary_path.exists(),
        "poisoned PATH executed under lowercase env!"
    );

    // Repo-local `.git/config` `core.fsmonitor` disabled by `-c core.fsmonitor=false`.
    let local_fsmon = if cfg!(windows) {
        format!("cmd /c echo LOCAL_HIT >> \"{}\"", canary_local.display())
    } else {
        format!("sh -c 'echo LOCAL_HIT >> \"{}\"'", canary_local.display())
    };
    git_ok(&repo, &["config", "core.fsmonitor", &local_fsmon]);
    for args in [
        &["runner-gate", "--json"][..],
        &["suppress-scan", "--corpus", "--json"],
        &["analyze", "--json"],
        &["diff-impact", "--json"],
    ] {
        assert_eq!(run_chisel(&repo, args, &[]).status.code(), Some(0));
        assert!(
            !canary_local.exists(),
            "repo-local fsmonitor executed on {args:?}!"
        );
    }

    // Trusted git executable + command invariants.
    let trusted = os_trust::trusted_git_executable().expect("trusted git");
    assert!(trusted.is_absolute());
    #[cfg(windows)]
    assert!(trusted
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("exe")));
    assert!(os_trust::resolve_git_in_path_list(
        std::slice::from_ref(&poison_bin),
        &[std::env::temp_dir()]
    )
    .is_none());
    assert!(os_trust::resolve_git_in_path_list(&[PathBuf::from("relative/bin")], &[]).is_none());

    let cmd = real_git_command(".", &["status"]);
    assert_ne!(cmd.get_program().to_string_lossy(), "git");
    let args: Vec<String> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        args.first().map(String::as_str),
        Some("--no-optional-locks")
    );
    assert!(args
        .windows(2)
        .any(|w| w[0] == "-c" && w[1] == "core.fsmonitor=false"));
    let envs: Vec<(String, Option<String>)> = cmd
        .get_envs()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.map(|x| x.to_string_lossy().into_owned()),
            )
        })
        .collect();
    assert!(envs
        .iter()
        .any(|(k, v)| k == "GIT_CONFIG_NOSYSTEM" && v.as_deref() == Some("1")));
    let expected_global = if cfg!(windows) { "NUL" } else { "/dev/null" };
    assert!(envs
        .iter()
        .any(|(k, v)| k == "GIT_CONFIG_GLOBAL" && v.as_deref() == Some(expected_global)));

    let _ = fs::remove_dir_all(&repo);
    let _ = fs::remove_dir_all(&poison);
}
