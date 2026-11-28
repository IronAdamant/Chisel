//! Cargo-layout recognition and a dogfood check on this repository.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

fn scratch(name: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let p = std::env::temp_dir().join(format!("chisel-rust-{name}-{t}-{n}"));
    fs::create_dir_all(&p).unwrap();
    p
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn init_repo(dir: &Path) {
    git(dir, &["init", "-b", "main"]);
    git(dir, &["config", "user.email", "a@example.com"]);
    git(dir, &["config", "user.name", "Solo"]);
    git(dir, &["config", "commit.gpgsign", "false"]);
    git(dir, &["config", "core.autocrlf", "false"]);
}

fn commit_all(dir: &Path, msg: &str) {
    git(dir, &["add", "-A"]);
    let status = Command::new("git")
        .args(["commit", "-m", msg])
        .env("GIT_AUTHOR_DATE", "2024-03-01T00:00:00+00:00")
        .env("GIT_COMMITTER_DATE", "2024-03-01T00:00:00+00:00")
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "{msg}");
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let dest = to.join(entry.file_name());
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            copy_tree(&entry.path(), &dest);
        } else {
            fs::copy(entry.path(), dest).unwrap();
        }
    }
}

fn names_in(doc: &chisel::json::Value, key: &str) -> Vec<String> {
    doc.get(key)
        .and_then(|v| v.as_array())
        .unwrap_or(&[])
        .iter()
        .filter_map(|row| {
            row.get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
        .collect()
}

fn paths_in(doc: &chisel::json::Value, key: &str) -> Vec<String> {
    doc.get(key)
        .and_then(|v| v.as_array())
        .unwrap_or(&[])
        .iter()
        .filter_map(|row| {
            row.get("file_path")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
        .collect()
}

#[test]
fn cargo_layout_links_tests_and_skips_them_as_code() {
    let dir = scratch("crate");
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rust_crate");
    copy_tree(&fixture, &dir);
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    let summary = engine.analyze().unwrap();
    let summary_text = chisel::json::to_string(&summary).unwrap();
    assert!(
        summary_text.contains("\"test_files_found\":2")
            || summary_text.contains("\"test_files_found\": 2"),
        "{summary_text}"
    );
    let snap = chisel::json::parse(&fs::read_to_string(store.join("store")).unwrap()).unwrap();
    let test_names = names_in(&snap, "test_units");
    assert!(
        test_names.iter().any(|n| n == "checks_add_values"),
        "{test_names:?}"
    );
    assert!(
        test_names
            .iter()
            .any(|n| n == "checks_add_values_from_crate_tests"),
        "{test_names:?}"
    );
    assert!(
        test_names.iter().any(|n| n == "checks_add_values_async"),
        "{test_names:?}"
    );
    assert!(
        test_names.iter().any(|n| n == "checks_add_values_cases"),
        "{test_names:?}"
    );
    assert!(
        !test_names.iter().any(|n| n == "helper_not_a_test"),
        "{test_names:?}"
    );
    assert!(
        !test_names.iter().any(|n| n == "add_values"),
        "{test_names:?}"
    );

    let suggested = engine.suggest_tests("src/a.rs").unwrap();
    let suggested_text = chisel::json::to_string(&suggested).unwrap();
    assert!(suggested_text.contains("tests/a.rs"), "{suggested_text}");
    assert!(
        suggested_text.contains("checks_add_values"),
        "{suggested_text}"
    );
    let inline = suggested
        .as_array()
        .unwrap()
        .iter()
        .find(|row| {
            row.get("test_id").and_then(|v| v.as_str()) == Some("src/a.rs:checks_add_values")
        })
        .unwrap_or_else(|| panic!("inline #[test] in src/a.rs not suggested: {suggested_text}"));
    assert_ne!(
        inline.get("source").and_then(|v| v.as_str()),
        Some("fallback"),
        "{suggested_text}"
    );
    // Edges are a compact table on disk; the store expands them.
    let loaded = chisel::store::Store::open(&store).unwrap();
    let edges = loaded.rows("test_edges");
    let inline_targets: Vec<&str> = edges
        .iter()
        .filter(|e| e.get("test_id").and_then(|v| v.as_str()) == Some("src/a.rs:checks_add_values"))
        .filter_map(|e| e.get("code_id").and_then(|v| v.as_str()))
        .collect();
    assert_eq!(
        inline_targets,
        vec!["src/a.rs:add_values:function"],
        "{inline_targets:?}"
    );

    fs::write(
        dir.join("src/a.rs"),
        fs::read_to_string(dir.join("src/a.rs")).unwrap() + "\n// touched\n",
    )
    .unwrap();
    let impact = engine.diff_impact().unwrap();
    let impact_text = chisel::json::to_string(&impact).unwrap();
    assert!(impact_text.contains("tests/a.rs"), "{impact_text}");

    let gaps = engine
        .dispatch("test_gaps", &chisel::json::Value::object(vec![]))
        .unwrap();
    let gap_list = gaps.as_array().unwrap_or(&[]);
    assert!(
        gap_list.iter().all(|row| {
            let path = row.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
            let name = row.get("name").and_then(|v| v.as_str()).unwrap_or("");
            !path.starts_with("tests/")
                && name != "checks_add_values"
                && name != "helper_not_a_test"
        }),
        "{gap_list:?}"
    );
    assert!(
        gap_list
            .iter()
            .any(|row| row.get("name").and_then(|v| v.as_str()) == Some("unused_root")),
        "{gap_list:?}"
    );

    let risk = engine.risk_map().unwrap();
    let risk_paths = paths_in(&risk, "files");
    assert!(
        risk_paths.iter().all(|path| !path.starts_with("tests/")),
        "{risk_paths:?}"
    );
    assert!(
        risk_paths.iter().any(|path| path == "src/a.rs"),
        "{risk_paths:?}"
    );
}

#[test]
fn empty_project_hint_names_the_rust_tests_directory() {
    let dir = scratch("hint");
    fs::write(dir.join("lib.rs"), "pub fn value() -> i32 { 1 }\n").unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let mut engine = chisel::Engine::open(&dir, Some(&dir.join("store"))).unwrap();
    let summary = chisel::json::to_string(&engine.analyze().unwrap()).unwrap();
    assert!(summary.contains("tests/*.rs"), "{summary}");
    assert!(summary.contains("#[test]"), "{summary}");
    assert!(
        summary.contains("test_*.py") && summary.contains("*.spec.ts"),
        "{summary}"
    );
}

fn mcp_binary() -> PathBuf {
    let chisel = PathBuf::from(env!("CARGO_BIN_EXE_chisel"));
    let name = match chisel.extension().and_then(|ext| ext.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case("exe") => "chisel-mcp.exe",
        _ => "chisel-mcp",
    };
    chisel.with_file_name(name)
}

#[test]
fn version_flag_prints_the_package_version() {
    let version = env!("CARGO_PKG_VERSION");
    let bins = [PathBuf::from(env!("CARGO_BIN_EXE_chisel")), mcp_binary()];
    for bin in &bins {
        let out = Command::new(bin).arg("--version").output().unwrap();
        assert!(
            out.status.success(),
            "{} {}",
            bin.display(),
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains(version), "{}: {text}", bin.display());
    }
    let unknown = Command::new(env!("CARGO_BIN_EXE_chisel"))
        .arg("--not-a-real-flag")
        .output()
        .unwrap();
    assert!(!unknown.status.success());
    let err = String::from_utf8_lossy(&unknown.stderr);
    assert!(
        err.contains("unknown flag --not-a-real-flag") && err.contains("--help` lists the flags"),
        "{err}"
    );
}

#[test]
fn this_repo_suggests_a_rust_test_for_analyze() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let store = scratch("dogfood");
    let mut engine = chisel::Engine::open(&root, Some(&store)).unwrap();
    engine.analyze().unwrap();
    let suggested = engine.suggest_tests("src/engine/analyze.rs").unwrap();
    let rows = suggested.as_array().expect("suggest-tests list");
    assert!(
        rows.iter().any(|row| {
            let path = row.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
            let rest = path.strip_prefix("tests/").unwrap_or("");
            rest.ends_with(".rs") && !rest.contains('/')
        }),
        "{suggested:?}"
    );
    let risk = engine.risk_map().unwrap();
    for path in paths_in(&risk, "files") {
        assert!(
            !path.starts_with("tests/"),
            "risk-map listed a test path as code: {path}"
        );
    }
    let gaps = engine
        .dispatch("test_gaps", &chisel::json::Value::object(vec![]))
        .unwrap();
    for row in gaps.as_array().unwrap_or(&[]) {
        let path = row.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
        assert!(
            !path.starts_with("tests/"),
            "test-gaps listed a test path as code: {path}"
        );
    }
}

#[test]
fn ambiguous_rust_calls_link_only_where_the_call_points() {
    let dir = scratch("narrow");
    let files: [(&str, &str); 9] = [
        ("Cargo.toml", "[package]\nname = \"sample\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        ("src/lib.rs", "pub mod a;\npub mod b;\npub mod c;\npub mod d;\npub mod e;\npub mod geom;\npub mod other;\n"),
        ("src/a.rs", "pub struct A;\n\nimpl A {\n    pub fn new() -> A {\n        A\n    }\n\n    pub fn len(&self) -> usize {\n        0\n    }\n}\n"),
        ("src/b.rs", "pub struct B;\n\nimpl B {\n    pub fn new() -> B {\n        B\n    }\n\n    pub fn len(&self) -> usize {\n        1\n    }\n}\n"),
        ("src/c.rs", "pub struct C;\n\nimpl C {\n    pub fn len(&self) -> usize {\n        2\n    }\n}\n"),
        ("src/d.rs", "pub struct D;\n\nimpl D {\n    pub fn len(&self) -> usize {\n        3\n    }\n}\n"),
        ("src/e.rs", "pub struct E;\n\nimpl E {\n    pub fn len(&self) -> usize {\n        4\n    }\n}\n"),
        ("src/geom.rs", "pub fn yaw(x: f32) -> f32 {\n    x\n}\n"),
        ("src/other.rs", "pub fn yaw(x: f32) -> f32 {\n    -x\n}\n"),
    ];
    for (p, t) in files {
        let path = dir.join(p);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, t).unwrap();
    }
    fs::create_dir_all(dir.join("tests")).unwrap();
    fs::write(
        dir.join("tests/t.rs"),
        "use sample::a::A;\nuse sample::geom::yaw;\n\n#[test]\nfn makes_an_a() {\n    let a = A::new();\n    let v: Vec<u8> = Vec::new();\n    assert_eq!(a.len() + v.len(), 0);\n    assert_eq!(yaw(1.0), 1.0);\n}\n",
    )
    .unwrap();
    init_repo(&dir);
    commit_all(&dir, "init");
    let store = dir.join("store");
    let mut engine = chisel::Engine::open(&dir, Some(&store)).unwrap();
    engine.analyze().unwrap();
    let snap = chisel::store::Store::open(&store).unwrap();
    let mut targets: Vec<&str> = snap
        .rows("test_edges")
        .iter()
        .filter(|e| e.get("test_id").and_then(|v| v.as_str()) == Some("tests/t.rs:makes_an_a"))
        .filter_map(|e| e.get("code_id").and_then(|v| v.as_str()))
        .collect();
    targets.sort();
    // A::new -> a.rs only (not b.rs); Vec::new -> nothing; `a.len()` has five definitions but
    // `a` is bound by `let a = A::new()` -> a.rs; `v.len()` is Vec's -> nothing; yaw is imported
    // from geom -> geom.rs, not other.rs.
    assert_eq!(
        targets,
        vec![
            "src/a.rs:len:function",
            "src/a.rs:new:function",
            "src/geom.rs:yaw:function"
        ]
    );
}
