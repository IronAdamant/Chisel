//! Pass #2 Adversarial QA P1 regression tests (`CH-P2-8`..`CH-P2-11`).

use chisel::json::{self, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_repo(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("chisel-p2qa-p1-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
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

fn git(dir: &Path, args: &[&str]) {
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

fn run_chisel(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_chisel"))
        .args(args)
        .current_dir(dir)
        .env_remove("CHISEL_PROJECT_DIR")
        .env_remove("CHISEL_STORAGE_DIR")
        .env_remove("MEM_HARNESS")
        .output()
        .unwrap()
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

#[test]
fn ch_p2_8_corpus_refuses_in_repo_junction_and_staged_120000_symlink() {
    // (a) In-repo directory junction `linked_src -> src`.
    let r1 = temp_repo("p2-8-junc");
    write_file(&r1, "src/a.rs", b"pub fn a() -> i32 { 1 }\n");
    commit_all(&r1);
    let linked = r1.join("linked_src");
    assert!(make_dir_link(&r1.join("src"), &linked));
    for cmd in [
        &["suppress-scan", "--corpus", "--json"][..],
        &["runner-gate", "--corpus", "--json"],
    ] {
        let out = run_chisel(&r1, cmd);
        assert_eq!(
            out.status.code(),
            Some(1),
            "{cmd:?}: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        assert!(
            parse_stdout(&out)
                .get("skipped_files")
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                >= 1
        );
    }
    let _ = fs::remove_dir(&linked).or_else(|_| fs::remove_file(&linked));
    let _ = fs::remove_dir_all(&r1);

    // (b) Staged 120000 symlink checked out as regular file (`core.symlinks=false`).
    let r2 = temp_repo("p2-8-120000");
    write_file(&r2, "src/a.rs", b"pub fn a() -> i32 { 1 }\n");
    commit_all(&r2);
    let blob_out = Command::new("git")
        .args(["hash-object", "-w", "--stdin"])
        .current_dir(&r2)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .and_then(|mut c| {
            c.stdin.take().unwrap().write_all(b"a.rs").unwrap();
            c.wait_with_output()
        })
        .unwrap();
    let blob = String::from_utf8_lossy(&blob_out.stdout).trim().to_string();
    write_file(&r2, "src/sym_120000.rs", b"a.rs");
    git(
        &r2,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("120000,{blob},src/sym_120000.rs"),
        ],
    );
    for cmd in [
        &["suppress-scan", "--corpus", "--json"][..],
        &["runner-gate", "--corpus", "--json"],
    ] {
        let out = run_chisel(&r2, cmd);
        assert_eq!(
            out.status.code(),
            Some(1),
            "{cmd:?}: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        assert!(
            parse_stdout(&out)
                .get("skipped_files")
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                >= 1
        );
    }
    let _ = fs::remove_dir_all(&r2);
}

#[test]
fn ch_p2_9_sgconfig_nested_forbidden_test_configs_not_carved_out() {
    let repo = temp_repo("p2-9-sgconfig");
    write_file(
        &repo,
        "sgconfig.yml",
        b"testConfigs:\n  - crates/sub/tests\n  - pkg/gates\n  - sub/.github/workflows\n  - rule-tests\n",
    );
    write_file(
        &repo,
        "crates/sub/tests/c.yml",
        b"id: x\n# ast-grep-ignore\n",
    );
    write_file(&repo, "pkg/gates/d.yaml", b"id: y\n# ast-grep-ignore\n");
    write_file(
        &repo,
        "sub/.github/workflows/ci.yml",
        b"name: ci\n# ast-grep-ignore\n",
    );
    write_file(
        &repo,
        "rule-tests/ok.yml",
        b"id: valid-fixture\n# ast-grep-ignore\n",
    );
    commit_all(&repo);

    let out = run_chisel(&repo, &["suppress-scan", "--corpus", "--json", "--verbose"]);
    assert_eq!(out.status.code(), Some(1));
    let flagged: Vec<String> = parse_stdout(&out)
        .get("violations")
        .and_then(|v| v.as_array())
        .unwrap()
        .iter()
        .filter_map(|v| v.get("file").and_then(|f| f.as_str()).map(str::to_string))
        .collect();
    for expected in [
        "crates/sub/tests/c.yml",
        "pkg/gates/d.yaml",
        "sub/.github/workflows/ci.yml",
    ] {
        assert!(
            flagged.iter().any(|f| f == expected),
            "missed {expected}: {flagged:?}"
        );
    }
    assert!(!flagged.iter().any(|f| f == "rule-tests/ok.yml"));
    let _ = fs::remove_dir_all(&repo);
}

#[test]
fn ch_p2_10_suppress_scan_rationale_blanket_shellcheck_and_polyglot() {
    let repo = temp_repo("p2-10-evasions");
    let bad_files: &[(&str, &[u8])] = &[
        (
            "src/e1.js",
            b"/* eslint-disable-next-line no-eval -- */ eval(x);\n",
        ),
        (
            "src/e2.c",
            b"/* NOLINT(bugprone-foo) why: */ int dangerous_call() { return 1; }\n",
        ),
        ("src/e3.py", b"x = 1 # noqa: ALL why: needed here\n"),
        (
            "src/e4.go",
            b"package p\n//nolint:all why: needed here\nfunc f() {}\n",
        ),
        (
            "src/e5.c",
            b"// NOLINT(bugprone-*) why: needed here\nint g() { return 1; }\n",
        ),
        ("src/e6.py", b"x = 1 # noqa: E501 why: aaa\n"),
        (
            "scripts/e7.sh",
            b"#!/bin/sh\n#shellcheck disable=SC2086\necho $x\n",
        ),
        (
            "scripts/e8.sh",
            b"#!/bin/sh\n#  shellcheck disable=SC2086\necho $x\n",
        ),
        ("src/e9.ts", b"// @ts-nocheck\nexport const a = 1;\n"),
        (
            "tests/e10.test.ts",
            b"test.only('a', () => {});\ntest.fixme('b', () => {});\n",
        ),
        ("src/e11.py", b"# mypy: ignore-errors\nx = 1\n"),
        ("src/e12.py", b"# pylint: disable=all\nx = 1\n"),
        ("src/e13.py", b"x = 1 # pyright: ignore\n"),
        ("src/e14.py", b"x = eval(y) # nosec\n"),
        (
            "src/e15_test.go",
            b"package p\nimport \"testing\"\nfunc TestX(tt *testing.T) { tt.Skip(\"x\") }\n",
        ),
        ("src/e16.go", b"package p\n/*nolint*/\nfunc h() {}\n"),
    ];
    for (p, b) in bad_files {
        write_file(&repo, p, b);
    }
    commit_all(&repo);

    let out = run_chisel(&repo, &["suppress-scan", "--corpus", "--json", "--verbose"]);
    assert_eq!(out.status.code(), Some(1));
    let flagged: Vec<String> = parse_stdout(&out)
        .get("violations")
        .and_then(|v| v.as_array())
        .unwrap()
        .iter()
        .filter_map(|v| v.get("file").and_then(|f| f.as_str()).map(str::to_string))
        .collect();
    for (p, _) in bad_files {
        assert!(
            flagged.iter().any(|f| f == p),
            "missed {p}; flagged={flagged:?}"
        );
    }
    let _ = fs::remove_dir_all(&repo);

    // Valid CJK rationale must be accepted.
    let cjk_repo = temp_repo("p2-10-cjk");
    write_file(
        &cjk_repo,
        "src/ok.py",
        "x = 1  # noqa: E501 why: 日本語の正当な理由\n".as_bytes(),
    );
    commit_all(&cjk_repo);
    let ok = run_chisel(&cjk_repo, &["suppress-scan", "--corpus", "--json"]);
    assert_eq!(
        ok.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&ok.stdout)
    );
    let _ = fs::remove_dir_all(&cjk_repo);
}

#[test]
fn ch_p2_11_bijection_diff_allman_enums_c_octal_and_single_line_rust() {
    let repo = temp_repo("p2-11-bij");
    write_file(
        &repo,
        "allman.h",
        b"enum State\n{\n    INIT = 0,\n    RUN = 1\n};\n",
    );
    write_file(
        &repo,
        "allman_bad.rs",
        b"pub enum State\n{\n    Init = 99,\n    Crash = 42,\n}\n",
    );
    write_file(&repo, "oct.h", b"#define MODE 0755\n");
    write_file(&repo, "oct_ok.rs", b"pub const MODE: u32 = 0o755;\n");
    write_file(&repo, "oct_bug.rs", b"pub const MODE: u32 = 755;\n");
    write_file(
        &repo,
        "single.rs",
        b"pub enum Kind { A = 1, B = 2 }\npub const AFTER: u32 = 3;\n",
    );
    write_file(
        &repo,
        "single.h",
        b"enum Kind { A = 1, B = 2 };\n#define AFTER 3\n",
    );
    write_file(
        &repo,
        "unparsed_a.rs",
        b"fn only_code() { let _ = 1 + 2; }\n",
    );
    write_file(
        &repo,
        "unparsed_b.c",
        b"int only_code(void) { return 3; }\n",
    );
    commit_all(&repo);

    let o_allman = run_chisel(
        &repo,
        &[
            "bijection-diff",
            "--ref",
            "allman.h",
            "--target",
            "allman_bad.rs",
            "--normalize-names",
            "--json",
        ],
    );
    assert_eq!(o_allman.status.code(), Some(1));

    let o_oct_ok = run_chisel(
        &repo,
        &[
            "bijection-diff",
            "--ref",
            "oct.h",
            "--target",
            "oct_ok.rs",
            "--json",
        ],
    );
    assert_eq!(o_oct_ok.status.code(), Some(0));

    let o_oct_bug = run_chisel(
        &repo,
        &[
            "bijection-diff",
            "--ref",
            "oct.h",
            "--target",
            "oct_bug.rs",
            "--json",
        ],
    );
    assert_eq!(o_oct_bug.status.code(), Some(1));

    let o_single = run_chisel(
        &repo,
        &[
            "bijection-diff",
            "--ref",
            "single.h",
            "--target",
            "single.rs",
            "--json",
        ],
    );
    assert_eq!(o_single.status.code(), Some(0));
    assert_eq!(
        parse_stdout(&o_single)
            .get("matched_count")
            .and_then(|v| v.as_i64()),
        Some(3)
    );

    let o_empty = run_chisel(
        &repo,
        &[
            "bijection-diff",
            "--ref",
            "unparsed_a.rs",
            "--target",
            "unparsed_b.c",
            "--json",
        ],
    );
    assert_eq!(
        o_empty.status.code(),
        Some(1),
        "empty extraction must fail closed"
    );
    let _ = fs::remove_dir_all(&repo);
}
