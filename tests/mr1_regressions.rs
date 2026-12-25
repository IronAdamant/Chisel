//! Meta-Adversarial Review #1 (`MR1-4`, `MR1-16`) regression tests for Chisel.

use chisel::json::{self, Value};
use chisel::os_trust;
use chisel::velum::stamp::{hash as stamp_hash, Scheme};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("chisel-mr1-{label}-{}-{n}", std::process::id()));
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
        // Use NTFS directory junction (`mklink /J`), which needs no admin elevation on Windows.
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
fn mr1_4_os_home_ignores_env_and_rejects_ancestor_junctions_or_symlinks() {
    // 1. os_home_dir() resolves the real OS account profile and ignores spoofed USERPROFILE/HOME.
    let real_home = os_trust::os_home_dir().expect("real OS home dir");
    assert!(real_home.is_absolute(), "{}", real_home.display());

    // 2. Live CLI rejects attacker-controlled USERPROFILE/HOME with attacker key + allowed_signers.
    let repo = temp_repo("mr1-4-spoof");
    let fake_home = temp_dir("mr1-4-fakehome");
    let target_line = "// ast-grep-ignore: rogue";
    write_file(&repo, "src/evil.rs", format!("{target_line}\n").as_bytes());
    commit_all(&repo);

    if let Ok(kg) = os_trust::system_ssh_keygen() {
        let key = fake_home.join("rogue_ed25519");
        let gen = Command::new(&kg)
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&key)
            .output()
            .unwrap();
        assert!(gen.status.success());
        let pub_key = fs::read_to_string(fake_home.join("rogue_ed25519.pub")).unwrap();
        let signers_dir = fake_home.join(".config/sigillum");
        fs::create_dir_all(&signers_dir).unwrap();
        fs::write(
            signers_dir.join("allowed_signers"),
            format!("attacker@evil.test {}\n", pub_key.trim()),
        )
        .unwrap();

        let line_hash = stamp_hash(target_line.as_bytes(), Scheme::C1)
            .unwrap()
            .to_string();
        let alw_body = format!(
            r#"{{"schema_version":1,"entries":[{{"id":"R1","ruleId":"law-g1.pre-ast-inline-ignore","path":"src/evil.rs","line":1,"lineSha256":"{line_hash}","reason":"spoofed"}}]}}"#
        );
        write_file(&repo, ".sigillum/allowlist.json", alw_body.as_bytes());
        let alw_path = repo.join(".sigillum/allowlist.json");
        let sign = Command::new(&kg)
            .args(["-Y", "sign", "-f"])
            .arg(&key)
            .args(["-n", "sigillum-allowlist"])
            .arg(&alw_path)
            .output()
            .unwrap();
        assert!(sign.status.success());

        let fake_s = fake_home.to_string_lossy().to_string();
        let spoof_env = [("USERPROFILE", fake_s.as_str()), ("HOME", fake_s.as_str())];
        let out = run_chisel(&repo, &["suppress-scan", "--corpus", "--json"], &spoof_env);
        assert_eq!(
            out.status.code(),
            Some(1),
            "spoofed USERPROFILE/HOME bypassed suppress-scan: {}",
            String::from_utf8_lossy(&out.stdout)
        );
    }

    // 3. Ancestor junction/symlink checks: clean passes; `.config`, `.config/sigillum`, `home` links all fail.
    let base = temp_dir("mr1-4-ancestors");
    let clean_home = base.join("clean_home");
    fs::create_dir_all(clean_home.join(".config/sigillum")).unwrap();
    fs::write(
        clean_home.join(".config/sigillum/allowed_signers"),
        "alice ssh-ed25519 AAAA\n",
    )
    .unwrap();
    assert!(os_trust::inspect_signers_under(&clean_home).is_ok());

    // `.config` junction/symlink -> rejected.
    let real_cfg = base.join("real_cfg");
    fs::create_dir_all(real_cfg.join("sigillum")).unwrap();
    fs::write(
        real_cfg.join("sigillum/allowed_signers"),
        "alice ssh-ed25519 AAAA\n",
    )
    .unwrap();
    let home_cfg_link = base.join("home_cfg_link");
    fs::create_dir_all(&home_cfg_link).unwrap();
    assert!(make_dir_link(&real_cfg, &home_cfg_link.join(".config")));
    let err_cfg = os_trust::inspect_signers_under(&home_cfg_link).unwrap_err();
    assert_eq!(err_cfg.code, "signers_invalid", "{}", err_cfg.message);

    // `.config/sigillum` junction/symlink -> rejected.
    let real_sig = base.join("real_sig");
    fs::create_dir_all(&real_sig).unwrap();
    fs::write(real_sig.join("allowed_signers"), "alice ssh-ed25519 AAAA\n").unwrap();
    let home_sig_link = base.join("home_sig_link");
    fs::create_dir_all(home_sig_link.join(".config")).unwrap();
    assert!(make_dir_link(
        &real_sig,
        &home_sig_link.join(".config").join("sigillum")
    ));
    let err_sig = os_trust::inspect_signers_under(&home_sig_link).unwrap_err();
    assert_eq!(err_sig.code, "signers_invalid", "{}", err_sig.message);

    // `home` itself as junction/symlink -> rejected.
    let linked_home = base.join("linked_home");
    assert!(make_dir_link(&clean_home, &linked_home));
    let err_home = os_trust::inspect_signers_under(&linked_home).unwrap_err();
    assert_eq!(err_home.code, "signers_invalid", "{}", err_home.message);

    let _ = fs::remove_dir_all(&repo);
    let _ = fs::remove_dir_all(&fake_home);
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn mr1_16_unsafe_device_root_tests_gates_carveout_and_empty_why_rejected() {
    let repo = temp_repo("mr1-16");
    write_file(&repo, "src/lib.rs", b"pub fn f() -> i32 { 1 }\n");
    commit_all(&repo);

    // (a) `\\?\CON` with `--allow-home-root` MUST fail closed across ready, warm, impact, and suppress-scan!
    let ready_out = run_chisel(
        &repo,
        &[
            "ready",
            "--project-root",
            r"\\?\CON",
            "--allow-home-root",
            "--json",
        ],
        &[],
    );
    assert_eq!(
        ready_out.status.code(),
        Some(1),
        "ready accepted \\\\?\\CON: {}",
        String::from_utf8_lossy(&ready_out.stdout)
    );
    let rj = parse_stdout(&ready_out);
    assert_eq!(rj.get("health").and_then(|v| v.as_str()), Some("ERROR"));
    assert_eq!(rj.get("ready").and_then(|v| v.as_bool()), Some(false));

    for cmd in [
        &[
            "warm",
            "--project-root",
            r"\\?\CON",
            "--allow-home-root",
            "--json",
        ][..],
        &[
            "impact",
            "src/lib.rs",
            "--project-root",
            r"\\?\CON",
            "--allow-home-root",
            "--json",
        ][..],
        &[
            "suppress-scan",
            "--corpus",
            "--project-root",
            r"\\?\CON",
            "--allow-home-root",
            "--json",
        ][..],
    ] {
        let out = run_chisel(&repo, cmd, &[]);
        assert_eq!(
            out.status.code(),
            Some(1),
            "cmd {:?} accepted \\\\?\\CON: stdout={} stderr={}",
            cmd,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // (b) `sgconfig.yml` `testConfigs: [tests, gates]` MUST NOT carve out `tests/*.yml` or `gates/*.yaml`!
    let r_carve = temp_repo("mr1-16-carve");
    write_file(&r_carve, "sgconfig.yml", b"testConfigs: [tests, gates]\n");
    write_file(
        &r_carve,
        "tests/suite.yml",
        b"steps:\n  - run: echo ok # ast-grep-ignore\n",
    );
    write_file(
        &r_carve,
        "gates/policy.yaml",
        b"rules:\n  - id: x # ast-grep-ignore\n",
    );
    commit_all(&r_carve);
    let carve_out = run_chisel(&r_carve, &["suppress-scan", "--corpus", "--json"], &[]);
    assert_eq!(
        carve_out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&carve_out.stdout)
    );
    let cj = parse_stdout(&carve_out);
    let viols = cj.get("violations").and_then(|v| v.as_array()).unwrap();
    assert!(
        viols
            .iter()
            .any(|v| v.get("file").and_then(|f| f.as_str()) == Some("tests/suite.yml")),
        "tests/suite.yml was carved out: {viols:?}"
    );
    assert!(
        viols
            .iter()
            .any(|v| v.get("file").and_then(|f| f.as_str()) == Some("gates/policy.yaml")),
        "gates/policy.yaml was carved out: {viols:?}"
    );

    // (c) Empty / sub-3-alpha why rationales MUST be rejected, while genuine prose passes.
    let r_why = temp_repo("mr1-16-why");
    write_file(&r_why, "src/a.py", b"x = 1  # noqa: E501 why:\n");
    write_file(
        &r_why,
        "src/b.ts",
        b"// eslint-disable-next-line no-console -- \nexport const b = 1;\n",
    );
    write_file(&r_why, "src/c.py", b"y = 2  # noqa: E501 why: ok\n");
    write_file(
        &r_why,
        "src/d.ts",
        b"// eslint-disable-next-line no-console -- why:\nexport const d = 1;\n",
    );
    write_file(
        &r_why,
        "src/e.cpp",
        b"// NOLINT(bugprone-foo) // why\nint e() { return 1; }\n",
    );
    commit_all(&r_why);
    let why_out = run_chisel(&r_why, &["suppress-scan", "--corpus", "--json"], &[]);
    assert_eq!(
        why_out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&why_out.stdout)
    );
    let wj = parse_stdout(&why_out);
    let w_viols = wj.get("violations").and_then(|v| v.as_array()).unwrap();
    for file in ["src/a.py", "src/b.ts", "src/c.py", "src/d.ts", "src/e.cpp"] {
        assert!(
            w_viols
                .iter()
                .any(|v| v.get("file").and_then(|f| f.as_str()) == Some(file)),
            "empty rationale in {file} bypassed suppress-scan: {w_viols:?}"
        );
    }

    // Valid prose (>= 3 ASCII alphabetic chars) still passes.
    let r_ok = temp_repo("mr1-16-why-ok");
    write_file(
        &r_ok,
        "src/good.py",
        b"x = 1  # noqa: E501 why: generated table\n",
    );
    write_file(
        &r_ok,
        "src/good.ts",
        b"// eslint-disable-next-line no-console -- CLI banner\nexport const g = 1;\n",
    );
    commit_all(&r_ok);
    let ok_out = run_chisel(&r_ok, &["suppress-scan", "--corpus", "--json"], &[]);
    assert_eq!(
        ok_out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&ok_out.stdout)
    );

    let _ = fs::remove_dir_all(&repo);
    let _ = fs::remove_dir_all(&r_carve);
    let _ = fs::remove_dir_all(&r_why);
    let _ = fs::remove_dir_all(&r_ok);
}
