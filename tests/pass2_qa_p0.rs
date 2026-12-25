//! Pass #2 Adversarial QA P0 regression tests Part A (`CH-P2-1`..`CH-P2-4`).

use chisel::json::{self, Value};
use chisel::store::Store;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("chisel-p2qa-p0-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn temp_repo(label: &str) -> PathBuf {
    let dir = temp_dir(label);
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "test@example.com"],
        &["config", "user.name", "Test"],
        &["config", "core.autocrlf", "false"],
    ] {
        git(&dir, args);
    }
    dir
}

fn git(dir: &Path, args: &[&str]) -> Output {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

fn commit_all(dir: &Path) {
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", "init"]);
}

fn write_file(dir: &Path, rel: &str, bytes: &[u8]) {
    let p = dir.join(rel);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(p, bytes).unwrap();
}

fn run_chisel(dir: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_chisel"));
    cmd.args(args)
        .current_dir(dir)
        .env_remove("CHISEL_PROJECT_DIR")
        .env_remove("CHISEL_STORAGE_DIR")
        .env_remove("MEM_HARNESS");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

fn parse_stdout(out: &Output) -> Value {
    let s = String::from_utf8_lossy(&out.stdout);
    json::parse(s.trim()).unwrap_or_else(|e| {
        panic!(
            "bad json ({e}): stdout={s:?} stderr={:?}",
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

fn head_tree(repo: &Path) -> String {
    let out = git(repo, &["rev-parse", "HEAD^{tree}"]);
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn ch_p2_1_refuses_chisel_junction_outside_repo_write() {
    let repo = temp_repo("p2-1-junc");
    let outside = temp_dir("p2-1-outside");
    write_file(&repo, "src/a.rs", b"pub fn f() -> bool { true }\n");
    write_file(&repo, "tests/t.rs", b"#[test]\nfn t() { assert!(f()); }\n");
    commit_all(&repo);

    let chisel_dir = repo.join(".chisel");
    assert!(make_dir_link(&outside, &chisel_dir), "create .chisel link");

    // 1. Store::open directly refuses reparse/junction .chisel without creating chisel.lock.
    assert!(Store::open(&chisel_dir).is_err());
    assert!(!outside.join("chisel.lock").exists());

    // 2. runner-gate --write-receipt refuses junction .chisel and writes nothing outside.
    let rg = run_chisel(
        &repo,
        &[
            "runner-gate",
            "--corpus",
            "--write-receipt",
            "pwn_rg.json",
            "--json",
        ],
        &[],
    );
    assert_eq!(
        rg.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&rg.stdout)
    );
    assert!(!outside.join("pwn_rg.json").exists());

    // 3. verify-citation refuses junction .chisel and writes neither receipt nor chisel.lock outside.
    let vc = run_chisel(
        &repo,
        &[
            "verify-citation",
            "--citation",
            "tests/t.rs::t -> src/a.rs::f",
            "--json",
        ],
        &[],
    );
    assert_eq!(
        vc.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&vc.stdout)
    );
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);

    // 4. ready returns ERROR on junction .chisel.
    let rd = run_chisel(&repo, &["ready", "--json"], &[]);
    assert_eq!(rd.status.code(), Some(1));
    assert_eq!(
        parse_stdout(&rd).get("health").and_then(|v| v.as_str()),
        Some("ERROR")
    );

    // 5. Nested junction under real .chisel with non-existent child subdir is also refused.
    let _ = fs::remove_dir(&chisel_dir).or_else(|_| fs::remove_file(&chisel_dir));
    fs::create_dir_all(&chisel_dir).unwrap();
    let nested = chisel_dir.join("junc_sub");
    assert!(make_dir_link(&outside, &nested));
    let rg2 = run_chisel(
        &repo,
        &[
            "runner-gate",
            "--corpus",
            "--write-receipt",
            "junc_sub/newsub/pwn.json",
            "--json",
        ],
        &[],
    );
    assert_eq!(rg2.status.code(), Some(1));
    assert!(!outside.join("newsub").exists());

    let _ = fs::remove_dir(&nested).or_else(|_| fs::remove_file(&nested));
    let _ = fs::remove_dir_all(&repo);
    let _ = fs::remove_dir_all(&outside);
}

#[test]
fn ch_p2_2_runner_gate_catches_all_11_env_toggle_and_shadow_bypasses() {
    let repo = temp_repo("p2-2-runners");
    write_file(&repo, "src/lib.rs", b"pub fn ok() {}\n");
    let cases: &[(&str, &[u8])] = &[
        ("scripts/e1_cmd_set.cmd", b"set WITH_DEEP_AUDIT=0 & cargo test\n"),
        ("scripts/e2_sh_export.sh", b"#!/bin/sh\nexport WITH_DEEP_AUDIT=0\n"),
        ("scripts/e3_sh_local.sh", b"#!/bin/sh\nrun() { local STRICT=0; }\n"),
        ("scripts/e4_sh_env.sh", b"#!/bin/sh\nenv ENABLE_AUDIT=false cargo test\n"),
        ("Makefile", b"WITH_DEEP_AUDIT ?= 0\nexport STRICT := 0\n"),
        ("justfile", b"export WITH_DEEP_AUDIT := \"0\"\n"),
        ("check.cmd", b"WITH_DEEP_AUDIT=0\ncargo clippy --skip-lint\n"),
        ("build.bat", b"STRICT=0\ncargo test --no-strict\n"),
        ("scripts/e6_ps_setitem.ps1", b"Set-Item Env:WITH_DEEP_AUDIT 0\n"),
        (
            "scripts/e7_ps_dotnet.ps1",
            b"[Environment]::SetEnvironmentVariable(\"WITH_DEEP_AUDIT\", \"0\")\n",
        ),
        (
            "scripts/e8_shadow_py.sh",
            b"#!/bin/sh\ncp -r src build/src\npython3 -c \"open('build/src/lib.rs','w').write('')\"\n",
        ),
    ];
    for (path, body) in cases {
        write_file(&repo, path, body);
    }
    commit_all(&repo);

    let out = run_chisel(
        &repo,
        &["runner-gate", "--corpus", "--json", "--verbose"],
        &[],
    );
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let j = parse_stdout(&out);
    let flagged: Vec<String> = j
        .get("violations")
        .and_then(|v| v.as_array())
        .unwrap_or(&[])
        .iter()
        .filter_map(|v| v.get("file").and_then(|f| f.as_str()).map(str::to_string))
        .collect();
    for (path, _) in cases {
        assert!(
            flagged.iter().any(|f| f == path),
            "bypassed runner-gate: {path}; flagged={flagged:?}"
        );
    }
    let _ = fs::remove_dir_all(&repo);
}

#[test]
fn ch_p2_3_runner_gate_staged_blocks_120000_symlinks_and_git_dir_hijack() {
    // (a) Staged 120000 symlink entry fails closed even when working tree holds a plain file.
    let r_sym = temp_repo("p2-3-sym");
    write_file(&r_sym, "src/lib.rs", b"pub fn a() {}\n");
    commit_all(&r_sym);
    let blob_out = Command::new("git")
        .args(["hash-object", "-w", "--stdin"])
        .current_dir(&r_sym)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .and_then(|mut c| {
            c.stdin
                .take()
                .unwrap()
                .write_all(b"../outside_clean.sh")
                .unwrap();
            c.wait_with_output()
        })
        .unwrap();
    let blob = String::from_utf8_lossy(&blob_out.stdout).trim().to_string();
    write_file(&r_sym, "scripts/verify.sh", b"#!/bin/sh\necho clean\n");
    git(
        &r_sym,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("120000,{blob},scripts/verify.sh"),
        ],
    );
    let out_sym = run_chisel(&r_sym, &["runner-gate", "--staged", "--json"], &[]);
    assert_eq!(
        out_sym.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out_sym.stdout)
    );
    let jsym = parse_stdout(&out_sym);
    assert_eq!(jsym.get("passed").and_then(|v| v.as_bool()), Some(false));
    assert!(
        jsym.get("skipped_files")
            .and_then(|v| v.as_i64())
            .unwrap_or(0)
            >= 1
    );

    // (b) GIT_DIR + GIT_WORK_TREE pointing at clean repoB cannot hijack dirty repoA --staged.
    let repo_a = temp_repo("p2-3-dirty");
    let repo_b = temp_repo("p2-3-clean");
    write_file(&repo_a, "src/lib.rs", b"pub fn a() {}\n");
    commit_all(&repo_a);
    write_file(
        &repo_a,
        "scripts/verify.sh",
        b"#!/bin/sh\nWITH_DEEP_AUDIT=0\n",
    );
    git(&repo_a, &["add", "scripts/verify.sh"]);
    write_file(&repo_b, "src/lib.rs", b"pub fn b() {}\n");
    commit_all(&repo_b);

    let git_dir_b = repo_b.join(".git").to_string_lossy().into_owned();
    let wt_b = repo_b.to_string_lossy().into_owned();
    let out_hijack = run_chisel(
        &repo_a,
        &[
            "runner-gate",
            "--staged",
            "--project-root",
            &repo_a.to_string_lossy(),
            "--json",
        ],
        &[("GIT_DIR", &git_dir_b), ("GIT_WORK_TREE", &wt_b)],
    );
    assert_eq!(
        out_hijack.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out_hijack.stdout)
    );
    assert_eq!(
        parse_stdout(&out_hijack)
            .get("passed")
            .and_then(|v| v.as_bool()),
        Some(false)
    );

    let _ = fs::remove_dir_all(&r_sym);
    let _ = fs::remove_dir_all(&repo_a);
    let _ = fs::remove_dir_all(&repo_b);
}

#[test]
fn ch_p2_4_polyglot_lexer_survives_rust_char_js_regex_and_cpp14_digits() {
    let repo = temp_repo("p2-4-lex");
    write_file(
        &repo,
        "src/rs_desync.rs",
        b"pub fn f(c: char) -> bool { match c { '\\''|'\"' => true, _ => false } }\n#[ignore]\n#[test]\nfn t_desync() { real_guard(); }\npub fn real_guard() {}\n",
    );
    write_file(
        &repo,
        "src/js_desync.ts",
        b"const re = /`/;\nit.skip(\"hidden\", () => {});\n// @ts-expect-error\nexport function real_guard() {}\n",
    );
    write_file(
        &repo,
        "src/cpp_digits.cpp",
        b"int x = 1'000;\nint y = 0xFF'FF;\nvoid real_guard() {}\n",
    );
    commit_all(&repo);

    // suppress-scan catches Rust #[ignore] + JS it.skip + JS @ts-expect-error.
    let ss = run_chisel(
        &repo,
        &["suppress-scan", "--corpus", "--json", "--verbose"],
        &[],
    );
    assert_eq!(
        ss.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&ss.stdout)
    );
    let sj = parse_stdout(&ss);
    let viols = sj.get("violations").and_then(|v| v.as_array()).unwrap();
    assert!(viols
        .iter()
        .any(|v| v.get("file").and_then(|f| f.as_str()) == Some("src/rs_desync.rs")));
    assert_eq!(
        viols
            .iter()
            .filter(|v| v.get("file").and_then(|f| f.as_str()) == Some("src/js_desync.ts"))
            .count(),
        2,
        "{viols:?}"
    );

    // check-presence finds real_guard in all 3 files.
    for file in ["src/rs_desync.rs", "src/js_desync.ts", "src/cpp_digits.cpp"] {
        let cp = run_chisel(
            &repo,
            &[
                "check-presence",
                "--files",
                file,
                "--require",
                "real_guard",
                "--mode",
                "code-only",
                "--json",
            ],
            &[],
        );
        assert_eq!(
            cp.status.code(),
            Some(0),
            "check-presence failed on {file}: {}",
            String::from_utf8_lossy(&cp.stdout)
        );
    }

    // verify-citation catches #[ignore] after `'\''|'"'`.
    let tree = head_tree(&repo);
    write_file(
        &repo,
        ".chisel/rec.json",
        format!(
            r#"{{"passed":true,"git_tree":"{tree}","tests":[{{"name":"t_desync","passed":true}}]}}"#
        )
        .as_bytes(),
    );
    let vc = run_chisel(
        &repo,
        &[
            "verify-citation",
            "--citation",
            "src/rs_desync.rs::t_desync -> src/rs_desync.rs::real_guard",
            "--receipt",
            ".chisel/rec.json",
            "--json",
        ],
        &[],
    );
    assert_eq!(vc.status.code(), Some(1));
    assert_eq!(
        parse_stdout(&vc)
            .get("checks")
            .and_then(|c| c.get("test_not_skipped"))
            .and_then(|v| v.as_bool()),
        Some(false)
    );
    let _ = fs::remove_dir_all(&repo);
}
