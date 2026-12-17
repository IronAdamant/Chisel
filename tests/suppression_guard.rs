//! Round 6 regression tests for the suppression guard, `allows_with_reason`,
//! `diff_impact` checkout/base_ref/head & default-lean vs `--verbose` output,
//! and linked-worktree map freshness (`behind_commits`, `analysed_at`).

use chisel::json::{self, Value};
use chisel::suppress::{scan_diff, Finding, Scan};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

fn scan_new_file(path: &str, content: &str) -> Scan {
    scan_diff(
        &BTreeMap::new(),
        &[(path.to_string(), content.to_string())],
        &|_| None,
    )
}

fn kinds(list: &[Finding]) -> Vec<(usize, &'static str)> {
    list.iter().map(|f| (f.line, f.kind.as_str())).collect()
}

fn section(body: &str) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for part in body.split("FILE ").filter(|p| !p.is_empty()) {
        let (name, rest) = part.split_once('\n').unwrap();
        m.insert(name.to_string(), rest.to_string());
    }
    m
}

fn scratch(name: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let p = std::env::temp_dir().join(format!(
        "chisel-r6-sup-{name}-{t}-{}",
        N.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&p).unwrap();
    p
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args([
            "-c",
            "user.email=t@example.com",
            "-c",
            "user.name=Tester",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_DATE", "2026-12-17T00:00:00+00:00")
        .env("GIT_COMMITTER_DATE", "2026-12-17T00:00:00+00:00")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn chisel_json(dir: &Path, args: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_chisel"))
        .arg("--json")
        .args(args)
        .arg("--project-dir")
        .arg(dir)
        .current_dir(dir)
        .env_remove("CHISEL_PROJECT_DIR")
        .env_remove("CHISEL_STORAGE_DIR")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{args:?}: {stdout} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    json::parse(stdout.trim()).unwrap_or_else(|e| panic!("{e:?}: {stdout}"))
}

#[test]
fn an_iterator_skip_is_never_a_suppression() {
    // The four lines of Q1 in the field report, and their relatives.
    let src = "\
fn f(p: &P, zs: &[Z], t: &[T], from: usize, inside: usize) {
    for r in p.regions.iter().skip(1) {}
    for (i, z) in zs.iter().enumerate().skip(from) {}
    let ok = t.iter().skip(inside).all(|x| x.ok());
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest: String = name.chars().skip(2).collect();
    for l in text.lines().skip_while(|l| l.is_empty()).step_by(2) {}
}
";
    let scan = scan_new_file("src/a.rs", src);
    assert!(scan.suppressions.is_empty(), "{:?}", scan.suppressions);
    for (path, line) in [
        (
            "src/a.py",
            "rows = list(itertools.islice(it, 3))  # skip(3) rows\nnext(reader.skip(1))\n",
        ),
        (
            "src/a.ts",
            "const rest = stream.skip(1).take(5);\nquery.skip(10).limit(5);\n",
        ),
        ("src/A.java", "var tail = list.stream().skip(1).toList();\n"),
        ("src/a.go", "it := iter.Skip(1)\nscanner.Skip()\n"),
        ("src/a.dart", "final rest = items.skip(1).toList();\n"),
    ] {
        let scan = scan_new_file(path, line);
        assert!(
            scan.suppressions.is_empty(),
            "{path}: {:?}",
            scan.suppressions
        );
    }
}

#[test]
fn test_skips_of_each_framework_are_found() {
    for (path, content) in [
        ("tests/a.rs", "#[test]\n#[ignore]\nfn slow() {}\n"),
        (
            "tests/b.rs",
            "#[test]\n#[ignore = \"needs the network\"]\nfn net() {}\n",
        ),
        (
            "tests/c.rs",
            "#[test]\n#[cfg_attr(windows, ignore)]\nfn unix_only() {}\n",
        ),
        (
            "a.test.ts",
            "import { it } from 'vitest';\nit.skip('adds', () => {});\n",
        ),
        ("b.test.js", "\ndescribe.skip('suite', () => {});\n"),
        ("c.spec.js", "\nxit('adds', () => {});\n"),
        ("d.spec.ts", "\ntest.describe.skip('group', () => {});\n"),
        (
            "test_a.py",
            "import pytest\n@pytest.mark.skip(reason='later')\ndef test_a(): pass\n",
        ),
        (
            "test_b.py",
            "import pytest\n@pytest.mark.skipif(sys.platform == 'win32', reason='x')\ndef test_b(): pass\n",
        ),
        (
            "a_test.go",
            "func TestA(t *testing.T) {\n\tt.Skip(\"later\")\n}\n",
        ),
        (
            "ATest.java",
            "class ATest {\n  @Disabled\n  @Test void a() {}\n}\n",
        ),
        (
            "BTest.java",
            "class BTest {\n  @Ignore(\"later\")\n  @Test public void b() {}\n}\n",
        ),
    ] {
        let scan = scan_new_file(path, content);
        assert_eq!(kinds(&scan.suppressions), vec![(2, "test_skip")], "{path}");
    }
}

#[test]
fn a_marker_inside_a_string_or_a_document_is_text() {
    let rust = "\
const PATTERNS: [&str; 3] = [\"#[ignore]\", \"@ts-ignore\", \"it.skip(\"];
fn fixture() -> &'static str {
    r#\"
#[test]
#[ignore]
#[allow(dead_code)]
fn inner() {}
\"#
}
// The guard reports #[ignore] and #[allow(unused)] when a diff adds them.
/* #[ignore] */
fn quote() -> char { '\"' }
#[doc = \"#[ignore] is reported\"]
fn after() {}
";
    let scan = scan_new_file("src/guard.rs", rust);
    assert!(scan.suppressions.is_empty(), "{:?}", scan.suppressions);
    assert!(scan.allows_with_reason.is_empty());
    let py = "\
def test_docs():
    \"\"\"
    @pytest.mark.skip is reported.
    \"\"\"
    text = \"x = 1  # noqa\"
    other = 'pytest.skip(\"x\")'
";
    assert!(scan_new_file("test_guard.py", py).suppressions.is_empty());
    let ts =
        "const sample = `\nit.skip('x', () => {});\n// @ts-ignore\n`;\nconst s = \"xit('a')\";\n";
    assert!(scan_new_file("a.test.ts", ts).suppressions.is_empty());
    let md = "Never commit with `--no-verify`.\n\n    #[ignore]\n    # noqa\n    gitleaks:allow\n";
    assert!(scan_new_file("docs/rules.md", md).suppressions.is_empty());
    assert!(scan_new_file(
        "src/a.rs",
        "// eslint-disable-next-line\n// NOLINT\n// noqa\n"
    )
    .suppressions
    .is_empty());
    assert!(
        scan_new_file("src/git.rs", "let a = [\"commit\", \"--no-verify\"];\n")
            .suppressions
            .is_empty()
    );
}

#[test]
fn allows_with_a_reason_are_listed_apart_from_bare_ones() {
    let src = "\
#[allow(dead_code)]
fn a() {}
#[allow(clippy::too_many_arguments, reason = \"mirrors the wire format\")]
fn b() {}
#[expect(unused_variables, reason = \"kept for the next step\")]
fn c() {}
#[expect(unused)]
fn d() {}
#[allow(
    clippy::type_complexity,
    reason = \"one use, spelled out\"
)]
fn e() {}
#![allow(warnings)]
#[allow(dead_code, reason = \"\")]
fn f() {}
#[cfg_attr(test, allow(dead_code, reason = \"only tests call it\"))]
fn g() {}
#[cfg_attr(test, allow(dead_code))]
fn h() {}
#[allowed_custom]
#[ignored_attr]
fn i() {}
";
    let scan = scan_new_file("src/a.rs", src);
    assert_eq!(
        kinds(&scan.suppressions),
        vec![
            (1, "lint_allow"),
            (7, "lint_allow"),
            (14, "lint_allow"),
            (15, "lint_allow"),
            (19, "lint_allow")
        ]
    );
    assert_eq!(
        kinds(&scan.allows_with_reason),
        vec![
            (3, "lint_allow"),
            (5, "lint_allow"),
            (9, "lint_allow"),
            (17, "lint_allow")
        ]
    );
    assert_eq!(scan.suppressions[0].text, "#[allow(dead_code)]");
    assert_eq!(scan.suppressions[0].file, "src/a.rs");
}

#[test]
fn lint_comments_hook_bypasses_and_secret_allows_count_where_they_act() {
    let cases: [(&str, &str, &str); 9] = [
        ("a.py", "x = compute()  # noqa: E501\n", "lint_comment"),
        (
            "a.py",
            "x: int = f()  # type: ignore[assignment]\n",
            "lint_comment",
        ),
        ("a.ts", "// @ts-ignore\n", "lint_comment"),
        ("a.ts", "// @ts-expect-error later\n", "lint_comment"),
        ("a.js", "/* eslint-disable no-console */\n", "lint_comment"),
        ("a.go", "x := f() //nolint:errcheck\n", "lint_comment"),
        (
            "a.cpp",
            "int x = (int)y; // NOLINT(google-readability-casting)\n",
            "lint_comment",
        ),
        (
            "scripts/push.sh",
            "git push --no-verify origin main\n",
            "hook_bypass",
        ),
        (
            "config.env",
            "KEY=abc123 # gitleaks:allow\n",
            "secret_scan_allow",
        ),
    ];
    for (path, content, kind) in cases {
        let scan = scan_new_file(path, content);
        assert_eq!(
            kinds(&scan.suppressions),
            vec![(1, kind)],
            "{path}: {content}"
        );
    }
    assert!(
        scan_new_file("scripts/push.sh", "# never push with --no-verify\n")
            .suppressions
            .is_empty()
    );
    assert!(scan_new_file("a.py", "noqa = 1\nx = 'type: ignore'\n")
        .suppressions
        .is_empty());
}

#[test]
fn only_what_the_diff_adds_is_reported() {
    let edit =
        section("FILE a.py\n@@ -3 +3 @@\n-x = one()  # noqa: E501\n+x = two()  # noqa: E501\n");
    assert!(scan_diff(&edit, &[], &|_| None).suppressions.is_empty());
    let wider = section(
        "FILE a.py\n@@ -3 +3 @@\n-x = one()  # noqa: E501\n+x = one()  # noqa: E501,F401\n",
    );
    assert_eq!(scan_diff(&wider, &[], &|_| None).suppressions.len(), 1);
    let indent = section("FILE tests/t.rs\n@@ -1,3 +1,5 @@\n-#[test]\n-#[ignore]\n-fn slow() {}\n+mod m {\n+    #[test]\n+    #[ignore]\n+    fn slow() {}\n+}\n");
    assert!(scan_diff(&indent, &[], &|_| None).suppressions.is_empty());
    let moved = section("FILE tests/a.rs\n@@ -10,3 +9,0 @@\n-#[test]\n-#[ignore]\n-fn slow() {}\nFILE tests/b.rs\n@@ -0,0 +1,3 @@\n+#[test]\n+#[ignore]\n+fn slow() {}\n");
    assert!(scan_diff(&moved, &[], &|_| None).suppressions.is_empty());
    let swapped =
        section("FILE tests/a.rs\n@@ -2 +1,0 @@\n-#[ignore]\n@@ -8,0 +8 @@\n+#[ignore]\n");
    let scan = scan_diff(&swapped, &[], &|_| None);
    assert_eq!(kinds(&scan.suppressions), vec![(8, "test_skip")]);
    let other = section(
        "FILE tests/a.rs\n@@ -1,2 +0,0 @@\n-#[ignore]\n-fn a() {}\nFILE tests/b.rs\n@@ -0,0 +1,2 @@\n+#[ignore]\n+fn b() {}\n",
    );
    assert_eq!(scan_diff(&other, &[], &|_| None).suppressions.len(), 1);
    let plain = section("FILE tests/a.rs\n@@ -4,0 +5 @@\n+#[ignore]\n");
    let scan = scan_diff(&plain, &[], &|_| None);
    assert_eq!(kinds(&scan.suppressions), vec![(5, "test_skip")]);
    assert_eq!(scan.suppressions[0].text, "#[ignore]");
}

#[test]
fn the_whole_file_decides_what_is_a_string() {
    let file = "fn fixture() -> &'static str {\n    r#\"\n#[ignore]\nfn inner() {}\n\"#\n}\n";
    let diff = section("FILE src/fix.rs\n@@ -2,0 +3 @@\n+#[ignore]\n");
    let with_file = scan_diff(&diff, &[], &|_| Some(file.to_string()));
    assert!(
        with_file.suppressions.is_empty(),
        "{:?}",
        with_file.suppressions
    );
    assert_eq!(scan_diff(&diff, &[], &|_| None).suppressions.len(), 1);
    let stale = scan_diff(&diff, &[], &|_| Some("fn other() {}\n".to_string()));
    assert_eq!(stale.suppressions.len(), 1);
}

#[test]
fn diff_impact_end_to_end_q1_iterators_allows_with_reason_and_worktree_refreshes_main() {
    let dir = scratch("e2e");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("tests")).unwrap();
    fs::write(dir.join(".gitignore"), ".chisel/\n").unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(dir.join("src/lib.rs"), "pub fn base() -> usize { 1 }\n").unwrap();
    fs::write(
        dir.join("tests/t.rs"),
        "#[test]\nfn checks_base() { assert_eq!(demo::base(), 1); }\n",
    )
    .unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "init"]);

    chisel_json(&dir, &["analyze"]);

    // Advance main by 2 commits after analysis so main's map is behind.
    fs::write(dir.join("src/lib.rs"), "pub fn base() -> usize { 2 }\n").unwrap();
    git(&dir, &["commit", "-qam", "bump 1"]);
    fs::write(dir.join("src/lib.rs"), "pub fn base() -> usize { 3 }\n").unwrap();
    git(&dir, &["commit", "-qam", "bump 2"]);

    let behind_ready = chisel_json(&dir, &["ready"]);
    assert_eq!(
        behind_ready.get("behind_commits").and_then(|v| v.as_i64()),
        Some(2),
        "{behind_ready:?}"
    );
    assert!(
        behind_ready
            .get("analysed_at")
            .and_then(|v| v.as_str())
            .is_some_and(|s| s.ends_with('Z')),
        "{behind_ready:?}"
    );

    // Calling with `--no-auto-update` answers from the old map with `behind_commits` and `analysed_at`.
    let stale_ans = chisel_json(&dir, &["suggest-tests", "src/lib.rs", "--no-auto-update"]);
    assert_eq!(
        stale_ans.get("behind_commits").and_then(|v| v.as_i64()),
        Some(2),
        "{stale_ans:?}"
    );
    assert!(
        stale_ans
            .get("analysed_at")
            .and_then(|v| v.as_str())
            .is_some_and(|s| s.ends_with('Z')),
        "{stale_ans:?}"
    );

    // Create a linked worktree and add Q1's four iterator `.skip(` lines + 22 reasoned allows.
    let wt = scratch("wt").join("lane");
    git(
        &dir,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "lane",
            wt.to_str().unwrap(),
            "main",
        ],
    );
    let mut lane_src = String::from(
        "pub fn base() -> usize { 3 }\n\
pub fn q1(regions: &[usize], zs: &[usize], t: &[bool], from: usize, inside: usize) -> usize {\n\
    let a = regions.iter().skip(1).count();\n\
    let b = zs.iter().enumerate().skip(from).count();\n\
    let ok = t.iter().skip(inside).all(|x| *x);\n\
    let args: Vec<String> = std::env::args().skip(1).collect();\n\
    a + b + usize::from(ok) + args.len()\n\
}\n",
    );
    for idx in 0..22 {
        lane_src.push_str(&format!(
            "#[allow(dead_code, reason = \"keep helper {idx}\")]\nfn h{idx}() {{}}\n"
        ));
    }
    fs::write(wt.join("src/lib.rs"), lane_src).unwrap();
    git(
        &wt,
        &[
            "commit",
            "-qam",
            "lane adds q1 iterators and reasoned allows",
        ],
    );

    let diff = chisel_json(&dir, &["diff-impact", "--worktree", wt.to_str().unwrap()]);
    assert_eq!(
        diff.get("suppressions")
            .and_then(|v| v.as_array())
            .map(|a| a.len()),
        Some(0),
        "iterator .skip( and reasoned allows must not appear in suppressions: {diff:?}"
    );
    assert_eq!(
        diff.get("allows_with_reason")
            .and_then(|v| v.as_array())
            .map(|a| a.len()),
        Some(20),
        "allows_with_reason capped at 20: {diff:?}"
    );
    assert_eq!(
        diff.get("allows_with_reason_total")
            .and_then(|v| v.as_i64()),
        Some(22),
        "{diff:?}"
    );
    assert!(
        diff.get("checkout")
            .and_then(|v| v.as_str())
            .is_some_and(|c| c.contains("lane")),
        "checkout must identify the worktree: {diff:?}"
    );
    assert!(
        diff.get("base_ref").and_then(|v| v.as_str()).is_some(),
        "{diff:?}"
    );
    assert!(
        diff.get("head").and_then(|v| v.as_str()).is_some(),
        "{diff:?}"
    );

    // Crucial: main's map was ALSO brought up to date by the worktree read call!
    let fresh_ready = chisel_json(&dir, &["ready"]);
    assert_eq!(
        fresh_ready.get("behind_commits").and_then(|v| v.as_i64()),
        Some(0),
        "main's map must follow HEAD even after worktree read calls: {fresh_ready:?}"
    );
}

#[test]
fn p1_evasion_and_false_positive_regressions() {
    // 1. Whitespace/newlines/comments between `#` and `[` in Rust attributes.
    let split_attr =
        "#[test]\n#\n[ignore]\nfn a() {}\n#/* comment */[allow(dead_code)]\nfn b() {}\n";
    let scan = scan_new_file("tests/split.rs", split_attr);
    assert_eq!(
        kinds(&scan.suppressions),
        vec![(2, "test_skip"), (5, "lint_allow")],
        "{:?}",
        scan.suppressions
    );

    // 2. Quoted text inside a comment before an empty reason must NOT count as a reason.
    let fake_reason = "#[allow(dead_code, reason = /* \"fake\" */ \"\")]\nfn c() {}\n";
    let scan = scan_new_file("src/fake.rs", fake_reason);
    assert_eq!(
        kinds(&scan.suppressions),
        vec![(1, "lint_allow")],
        "{:?}",
        scan.suppressions
    );
    assert!(
        scan.allows_with_reason.is_empty(),
        "{:?}",
        scan.allows_with_reason
    );

    // 3. Go raw backtick string containing `\` does NOT escape the closing backtick.
    let go_raw = "package p\nimport \"testing\"\nfunc TestRaw(t *testing.T) {\n\t_ = `\\`\n\tt.Skip(\"later\")\n\tx := 1 //nolint:all\n\t_ = x // gitleaks:allow\n}\n";
    let scan = scan_new_file("raw_test.go", go_raw);
    assert_eq!(
        kinds(&scan.suppressions),
        vec![
            (5, "test_skip"),
            (6, "lint_comment"),
            (7, "secret_scan_allow"),
        ],
        "{:?}",
        scan.suppressions
    );

    // 4. Deleting `reason = "..."` from an existing multiline `#[allow(...)]` is caught.
    let new_file = "#[allow(\n    dead_code,\n)]\nfn kept() {}\n";
    let diff = section("FILE src/attr.rs\n@@ -3 +2,0 @@\n-    reason = \"valid reason\"\n");
    let scan = scan_diff(&diff, &[], &|_| Some(new_file.to_string()));
    assert_eq!(
        kinds(&scan.suppressions),
        vec![(1, "lint_allow")],
        "{:?}",
        scan.suppressions
    );

    // 5. Python `# ruff: noqa` / `# flake8: noqa` caught; prose comments ignored.
    let py = "\
x = 1  # ruff: noqa: F401
y = 2  # flake8: noqa
# Never use type: ignore in this module
# Do not add noqa here
z = 3  # type: ignore[assignment]
";
    let scan = scan_new_file("src/p.py", py);
    assert_eq!(
        kinds(&scan.suppressions),
        vec![
            (1, "lint_comment"),
            (2, "lint_comment"),
            (5, "lint_comment")
        ],
        "{:?}",
        scan.suppressions
    );

    // 6. JS spaced/multiline `.skip(` caught; property access without call ignored.
    let js = "\
if (test.skip) return context.skip;
it . skip('spaced', () => {});
it
  .skip('multiline', () => {});
";
    let scan = scan_new_file("a.test.ts", js);
    assert_eq!(
        kinds(&scan.suppressions),
        vec![(2, "test_skip"), (4, "test_skip")],
        "{:?}",
        scan.suppressions
    );
}

#[test]
fn p1_mcp_worktree_bounded_refresh_serves_old_map_not_no_data() {
    let dir = scratch("mcp-wt");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("tests")).unwrap();
    fs::write(dir.join(".gitignore"), ".chisel/\n").unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(dir.join("src/lib.rs"), "pub fn val() -> i32 { 1 }\n").unwrap();
    fs::write(
        dir.join("tests/t.rs"),
        "#[test]\nfn checks_val() { assert_eq!(demo::val(), 1); }\n",
    )
    .unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    chisel_json(&dir, &["analyze"]);

    // Move main forward by 1 commit so main's snapshot is behind.
    fs::write(dir.join("src/lib.rs"), "pub fn val() -> i32 { 2 }\n").unwrap();
    git(&dir, &["commit", "-qam", "main moves"]);

    // Create a fresh linked worktree with an edit.
    let wt = scratch("mcp-wt-lane").join("lane");
    git(
        &dir,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "lane",
            wt.to_str().unwrap(),
            "main",
        ],
    );
    fs::write(dir.join("src/lib.rs"), "pub fn val() -> i32 { 2 }\n").unwrap();
    fs::write(wt.join("src/lib.rs"), "pub fn val() -> i32 { 3 }\n").unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_chisel"))
        .arg("serve-mcp")
        .current_dir(&dir)
        .env("CHISEL_MCP_WAIT_SECS", "0")
        .env("CHISEL_JOB_PACE_MS", "1500")
        .env_remove("CHISEL_PROJECT_DIR")
        .env_remove("CHISEL_STORAGE_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());

    let mut call = |id: i64, name: &str, args: &str| -> (bool, Value) {
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"{name}","arguments":{args}}}}}"#
        )
        .unwrap();
        stdin.flush().unwrap();
        let reply = loop {
            let mut line = String::new();
            assert!(out.read_line(&mut line).unwrap() > 0, "server closed");
            let msg = json::parse(line.trim()).unwrap();
            if msg.get("id").and_then(|v| v.as_i64()) == Some(id) {
                break msg.get("result").cloned().unwrap_or(msg);
            }
        };
        let is_err = reply
            .get("isError")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let text = reply
            .get("content")
            .and_then(|c| c.as_array())
            .and_then(|a| a.first())
            .and_then(|c| c.get("text"))
            .and_then(|v| v.as_str())
            .unwrap_or("{}");
        let body = json::parse(text).unwrap();
        let res = body.get("result").cloned().unwrap_or(body);
        (is_err, res)
    };

    let wt_arg = wt.to_string_lossy().replace('\\', "\\\\");
    let (is_err, first) = call(
        1,
        "diff_impact",
        &format!(r#"{{"worktree_root":"{wt_arg}"}}"#),
    );
    assert!(!is_err, "must not return isError/no_data: {first:?}");
    assert_eq!(
        first.get("overlay_files").and_then(|v| v.as_i64()),
        Some(0),
        "bounded-refresh reply must report 0 overlay_files, not total indexed files: {first:?}"
    );
    assert_ne!(
        first.get("status").and_then(|v| v.as_str()),
        Some("no_data"),
        "{first:?}"
    );
    assert!(
        first
            .get("behind_commits")
            .and_then(|v| v.as_i64())
            .is_some_and(|n| n >= 1),
        "{first:?}"
    );
    assert!(
        first.get("analysed_at").and_then(|v| v.as_str()).is_some(),
        "{first:?}"
    );
    let job_id = first
        .get("auto_update_job_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    assert!(!job_id.is_empty(), "expected auto_update_job_id: {first:?}");

    let (_, done) = call(
        2,
        "job_status",
        &format!(r#"{{"job_id":"{job_id}","waitSeconds":120}}"#),
    );
    assert_eq!(
        done.get("status").and_then(|v| v.as_str()),
        Some("completed"),
        "{done:?}"
    );

    let (is_err2, second) = call(
        3,
        "diff_impact",
        &format!(r#"{{"worktree_root":"{wt_arg}"}}"#),
    );
    assert!(!is_err2, "{second:?}");
    assert!(
        second.get("map_age").is_none() && second.get("behind_commits").is_none(),
        "after job completes, overlay refreshes cleanly: {second:?}"
    );
    let items = second
        .get("items")
        .and_then(|v| v.as_array())
        .unwrap_or(&[]);
    assert!(
        items
            .iter()
            .any(|r| r.get("test_id").and_then(|v| v.as_str()) == Some("tests/t.rs:checks_val")),
        "{second:?}"
    );

    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn p2_suppression_guard_edge_cases() {
    // 1. Editing a `reason`-bearing line immediately below an untouched `#[allow(dead_code)]`
    // MUST NOT falsely flag line 1.
    let untouched_file = "#[allow(dead_code)]\npub fn f(msg: &str) {}\n";
    let untouched_diff = section(
        "FILE src/lib.rs\n@@ -2 +2 @@\n-pub fn f(reason: &str) {}\n+pub fn f(msg: &str) {}\n",
    );
    let scan = scan_diff(&untouched_diff, &[], &|_| Some(untouched_file.to_string()));
    assert!(
        scan.suppressions.is_empty(),
        "untouched pre-existing #[allow] must not be flagged: {:?}",
        scan.suppressions
    );

    // 2. Rust raw string with trailing backslash `r#"path\"#` is a valid non-empty reason.
    let raw_bs = "#[allow(dead_code, reason = r#\"path\\\"#)]\nfn kept() {}\n";
    let scan = scan_new_file("src/raw.rs", raw_bs);
    assert!(scan.suppressions.is_empty(), "{:?}", scan.suppressions);
    assert_eq!(
        kinds(&scan.allows_with_reason),
        vec![(1, "lint_allow")],
        "{:?}",
        scan.allows_with_reason
    );

    // 3a. Blanking a split-line `reason =\n "keep for ffi"` string to `""` is caught.
    let blanked_file = "#[allow(\n    dead_code,\n    reason =\n    \"\",\n)]\nfn kept() {}\n";
    let blanked_diff =
        section("FILE src/split_reason.rs\n@@ -4 +4 @@\n-    \"keep for ffi\",\n+    \"\",\n");
    let scan = scan_diff(&blanked_diff, &[], &|_| Some(blanked_file.to_string()));
    assert_eq!(
        kinds(&scan.suppressions),
        vec![(1, "lint_allow")],
        "{:?}",
        scan.suppressions
    );

    // 3b. Replacing `inline,` with `ignore,` or `allow(dead_code),` inside existing `#[cfg_attr]`.
    let cfg_ignore_file = "#[cfg_attr(\n    all(),\n    ignore,\n)]\n#[test]\nfn t() {}\n";
    let cfg_ignore_diff = section("FILE tests/cfg.rs\n@@ -3 +3 @@\n-    inline,\n+    ignore,\n");
    let scan = scan_diff(&cfg_ignore_diff, &[], &|_| {
        Some(cfg_ignore_file.to_string())
    });
    assert_eq!(
        kinds(&scan.suppressions),
        vec![(1, "test_skip")],
        "{:?}",
        scan.suppressions
    );

    let cfg_allow_file = "#[cfg_attr(\n    all(),\n    allow(dead_code),\n)]\nfn helper() {}\n";
    let cfg_allow_diff =
        section("FILE src/cfg.rs\n@@ -3 +3 @@\n-    inline,\n+    allow(dead_code),\n");
    let scan = scan_diff(&cfg_allow_diff, &[], &|_| Some(cfg_allow_file.to_string()));
    assert_eq!(
        kinds(&scan.suppressions),
        vec![(1, "lint_allow")],
        "{:?}",
        scan.suppressions
    );

    // 4a. Jest/Vitest tagged template `test.skip.each\`a | b\`(...)`.
    let each_tpl = "test.skip.each`a | b`(\"c\", () => {});\n";
    let scan = scan_new_file("a.test.ts", each_tpl);
    assert_eq!(
        kinds(&scan.suppressions),
        vec![(1, "test_skip")],
        "{:?}",
        scan.suppressions
    );

    // 4b. Adding `.skip` on a continuation line under an existing `it`.
    let cont_file = "it\n  .skip(\"a\", () => {});\n";
    let cont_diff =
        section("FILE b.test.ts\n@@ -2 +2 @@\n-  (\"a\", () => {});\n+  .skip(\"a\", () => {});\n");
    let scan = scan_diff(&cont_diff, &[], &|_| Some(cont_file.to_string()));
    assert_eq!(
        kinds(&scan.suppressions),
        vec![(2, "test_skip")],
        "{:?}",
        scan.suppressions
    );
}

#[test]
fn p3_pure_deletion_around_untouched_rust_attributes() {
    // 1. Pure deletion of a `"`-bearing line immediately below an untouched single-line
    // `#[allow(dead_code)]` (`@@ -2 +1,0 @@`) MUST NOT flag line 1.
    let pure_del_file = "#[allow(dead_code)]\nfn f() {}\n";
    let pure_del_diff = section("FILE src/pure_del.rs\n@@ -2 +1,0 @@\n-// \"legacy\" helper\n");
    let scan = scan_diff(&pure_del_diff, &[], &|_| Some(pure_del_file.to_string()));
    assert!(
        scan.suppressions.is_empty(),
        "pure deletion below untouched #[allow] must not flag line 1: {:?}",
        scan.suppressions
    );

    // 2. Pure deletion of a `reason`-bearing line immediately below an untouched multiline
    // `#[allow(...)]` (`@@ -4 +3,0 @@`) MUST NOT flag line 1.
    let below_multi_file = "#[allow(\n    dead_code,\n)]\nfn f() {}\n";
    let below_multi_diff =
        section("FILE src/below_multi.rs\n@@ -4 +3,0 @@\n-// reason: old helper\n");
    let scan = scan_diff(&below_multi_diff, &[], &|_| {
        Some(below_multi_file.to_string())
    });
    assert!(
        scan.suppressions.is_empty(),
        "pure deletion below untouched multiline #[allow] must not flag: {:?}",
        scan.suppressions
    );

    // 3. Pure deletion at top of file (`@@ -1 +0,0 @@`) immediately above an untouched multiline
    // `#[allow(...)]` MUST NOT flag line 1.
    let above_multi_diff = section("FILE src/above_multi.rs\n@@ -1 +0,0 @@\n-// \"top\" banner\n");
    let scan = scan_diff(&above_multi_diff, &[], &|_| {
        Some(below_multi_file.to_string())
    });
    assert!(
        scan.suppressions.is_empty(),
        "pure deletion above untouched multiline #[allow] must not flag: {:?}",
        scan.suppressions
    );

    // 4. Positive control: pure deletion of `reason = "keep",` strictly INSIDE an enclosing
    // multiline `#[allow(...)]` (`@@ -3 +2,0 @@`) MUST still be caught.
    let inside_del_file = "#[allow(\n    dead_code,\n)]\nfn f() {}\n";
    let inside_del_diff =
        section("FILE src/inside_del.rs\n@@ -3 +2,0 @@\n-    reason = \"keep\",\n");
    let scan = scan_diff(&inside_del_diff, &[], &|_| {
        Some(inside_del_file.to_string())
    });
    assert_eq!(
        kinds(&scan.suppressions),
        vec![(1, "lint_allow")],
        "pure deletion of reason inside multiline #[allow] must still be caught: {:?}",
        scan.suppressions
    );

    // 5. Pure deletion with `-U3` context lines below untouched `#[allow(dead_code)]` MUST NOT flag.
    let ctx_diff = section(
        "FILE src/ctx_del.rs\n@@ -1,3 +1,2 @@\n #[allow(dead_code)]\n-// \"legacy\" helper\n fn f() {}\n",
    );
    let scan = scan_diff(&ctx_diff, &[], &|_| Some(pure_del_file.to_string()));
    assert!(
        scan.suppressions.is_empty(),
        "context-diff pure deletion below untouched #[allow] must not flag: {:?}",
        scan.suppressions
    );
}
