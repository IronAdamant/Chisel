//! Pass #1 Adversarial QA P0 regression tests for Chisel (all 5 P0 defects).

use chisel::json::{self, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_repo(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("chisel-p1qa-p0-{label}-{}-{n}", std::process::id()));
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

#[test]
fn p0_suppress_scan_rejects_blanket_pass2_same_line_shadowing_nul_and_sgconfig_ci() {
    // 1. Blanket Pass-2 suppressions (`noqa`, `type: ignore`, `nolint`, `@ts-expect-error`) fail.
    let r1 = temp_repo("blanket-p2");
    write_file(&r1, "src/a.py", b"x = 1 # noqa -- why: blanket\n");
    write_file(&r1, "src/b.py", b"y = 2 # type: ignore -- why: blanket\n");
    write_file(
        &r1,
        "src/c.go",
        b"package p\n//nolint -- why: blanket\nfunc f() {}\n",
    );
    write_file(
        &r1,
        "src/d.ts",
        b"// @ts-expect-error -- why: blanket\nexport const z = 1;\n",
    );
    commit_all(&r1);
    let out = run_chisel(&r1, &["--json", "suppress-scan", "--corpus"]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let j = parse_stdout(&out);
    assert_eq!(j.get("status").and_then(|v| v.as_str()), Some("fail"));
    assert_eq!(
        j.get("violations")
            .and_then(|v| v.as_array())
            .map(|a| a.len()),
        Some(4),
        "{j:?}"
    );
    let _ = fs::remove_dir_all(&r1);

    // 2. Same-line shadowing (`#[ignore] // NOLINT(foo)`, `gitleaks:allow eslint-disable-next-line`)
    //    AND NUL-byte blinding (`src/nulbyte.rs`).
    let r2 = temp_repo("shadow-nul");
    write_file(
        &r2,
        "tests/a.rs",
        b"#[ignore] // NOLINT(foo) -- why: hide\n#[test]\nfn t() {}\n",
    );
    write_file(
        &r2,
        "src/secret.ts",
        b"const k='AKIA1234567890123456'; // gitleaks:allow eslint-disable-next-line no-unused-vars -- why: hide\n",
    );
    write_file(
        &r2,
        "src/nulbyte.rs",
        b"// \x00 ast-grep-ignore\n#[ignore]\n#[allow(unsafe_code)]\npub fn hidden() {}\n",
    );
    commit_all(&r2);
    let out = run_chisel(&r2, &["--json", "suppress-scan", "--corpus"]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let j = parse_stdout(&out);
    let viols = j.get("violations").and_then(|v| v.as_array()).unwrap();
    for want in ["tests/a.rs", "src/secret.ts", "src/nulbyte.rs"] {
        assert!(
            viols
                .iter()
                .any(|v| v.get("file").and_then(|x| x.as_str()) == Some(want)),
            "missing violation for {want}: {viols:?}"
        );
    }
    let _ = fs::remove_dir_all(&r2);

    // 3. `sgconfig.yml` `testConfigs: [.github/workflows]` MUST NOT carve out CI YAML!
    let r3 = temp_repo("sgconfig-ci");
    write_file(&r3, "sgconfig.yml", b"testConfigs: [.github/workflows]\n");
    write_file(
        &r3,
        ".github/workflows/ci.yml",
        b"name: ci\n# ast-grep-ignore: carved out\non: [push]\n",
    );
    commit_all(&r3);
    let out = run_chisel(&r3, &["--json", "suppress-scan", "--corpus"]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let _ = fs::remove_dir_all(&r3);
}

#[test]
fn p0_bijection_diff_cli_containment_and_absolute_ntfs_ads_refusal() {
    let repo = temp_repo("contain-ads");
    let outside = repo
        .parent()
        .unwrap()
        .join(format!("chisel-outside-secret-{}.h", std::process::id()));
    fs::write(&outside, "#define SECRET_VAL 42\n").unwrap();
    write_file(
        &repo,
        "target_const.rs",
        b"pub const SECRET_VAL: usize = 42;\n",
    );
    write_file(&repo, "src/clean.rs", b"pub fn safe_fn() {}\n");
    commit_all(&repo);
    let root = repo.to_string_lossy().into_owned();

    // 1. CLI bijection-diff refuses relative `../` and absolute outside-repo paths.
    let rel_escape = format!("../{}", outside.file_name().unwrap().to_string_lossy());
    for bad_ref in [rel_escape.as_str(), &outside.to_string_lossy()] {
        let out = run_chisel(
            &repo,
            &[
                "--json",
                "--project-dir",
                &root,
                "bijection-diff",
                "--ref",
                bad_ref,
                "--target",
                "target_const.rs",
            ],
        );
        assert_eq!(
            out.status.code(),
            Some(1),
            "escaped via {bad_ref}: {}",
            String::from_utf8_lossy(&out.stdout)
        );
    }

    // 2. Absolute NTFS ADS refused in BOTH `check-presence --files` and `runner-gate --write-receipt`.
    let ads_file = format!("{}:evil", repo.join("src/clean.rs").to_string_lossy());
    let cp_out = run_chisel(
        &repo,
        &[
            "--json",
            "--project-dir",
            &root,
            "check-presence",
            "--files",
            &ads_file,
            "--require",
            "safe_fn()",
        ],
    );
    assert_eq!(
        cp_out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&cp_out.stdout)
    );

    let ads_receipt = format!(
        "{}:hiddenstream",
        repo.join(".chisel/r.json").to_string_lossy()
    );
    let rg_out = run_chisel(
        &repo,
        &[
            "--json",
            "--project-dir",
            &root,
            "runner-gate",
            "--write-receipt",
            &ads_receipt,
        ],
    );
    assert_eq!(
        rg_out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&rg_out.stdout)
    );

    let _ = fs::remove_file(&outside);
    let _ = fs::remove_dir_all(&repo);
}
