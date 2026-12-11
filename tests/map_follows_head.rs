//! Round 5 (a field report: the map sat 160 commits behind HEAD for two days because `update`
//! was a manual call, and `diff_impact` named tests from it). A read call after a commit brings
//! the map up to date first and says so (`map_refreshed`); an answer from a map still behind
//! says how far (`map_age`); `update` records the HEAD it brought the map to and reads every
//! commit in between, a merged branch's older ones too; `ready` calls a map behind HEAD ready;
//! a read scoped to one folder never shrinks the map; a lane's worktree is answered at its own
//! HEAD.

use chisel::json::{self, Value};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

fn scratch(name: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let p = std::env::temp_dir().join(format!(
        "chisel-r5-{name}-{t}-{}",
        N.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&p).unwrap();
    p
}

/// git with both dates set to `date`.
fn git_at(dir: &Path, date: &str, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_DATE", date)
        .env("GIT_COMMITTER_DATE", date)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn git(dir: &Path, args: &[&str]) -> String {
    git_at(dir, "2024-03-01T00:00:00+00:00", args)
}

const CARGO: &str = "[package]\nname = \"sample\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
const LIB: &str = "pub mod geom;\npub mod shapes;\n";
const GEOM: &str = "pub fn yaw(x: f32) -> f32 {\n    x * 2.0\n}\n\npub fn aligned(x: f32) -> bool {\n    yaw(x) > 1.0\n}\n";
const SHAPES: &str = "pub fn area(w: f32, h: f32) -> f32 {\n    w * h\n}\n\npub fn perimeter(w: f32, h: f32) -> f32 {\n    2.0 * (w + h)\n}\n";
const TESTS: &str = "use sample::geom::{aligned, yaw};\nuse sample::shapes::{area, perimeter};\n\n#[test]\nfn yaw_doubles() {\n    assert_eq!(yaw(1.0), 2.0);\n}\n\n#[test]\nfn aligned_past_one() {\n    assert!(aligned(1.0));\n}\n\n#[test]\nfn area_multiplies() {\n    assert_eq!(area(2.0, 3.0), 6.0);\n}\n\n#[test]\nfn perimeter_adds() {\n    assert_eq!(perimeter(2.0, 3.0), 10.0);\n}\n";

/// A one-crate repository on `main`, committed and never analysed.
fn repo() -> PathBuf {
    let dir = scratch("repo");
    for (p, t) in [
        ("Cargo.toml", CARGO),
        ("src/lib.rs", LIB),
        ("src/geom.rs", GEOM),
        ("src/shapes.rs", SHAPES),
        ("tests/t.rs", TESTS),
        (".gitignore", ".chisel/\n"),
    ] {
        let path = dir.join(p);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, t).unwrap();
    }
    git(&dir, &["init", "-q", "-b", "main"]);
    for (k, v) in [
        ("user.email", "a@example.com"),
        ("user.name", "Ann"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
    ] {
        git(&dir, &["config", k, v]);
    }
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    dir
}

fn edit(path: &Path, from: &str, to: &str) {
    let text = fs::read_to_string(path).unwrap();
    assert!(text.contains(from), "{from} not in {}", path.display());
    fs::write(path, text.replacen(from, to, 1)).unwrap();
}

/// A new test of `yaw` and a changed `yaw`, committed on the current branch.
fn commit_yaw_change(dir: &Path) {
    edit(&dir.join("src/geom.rs"), "x * 2.0", "x + x");
    edit(
        &dir.join("tests/t.rs"),
        "#[test]\nfn aligned_past_one",
        "#[test]\nfn yaw_of_zero() {\n    assert_eq!(yaw(0.0), 0.0);\n}\n\n#[test]\nfn aligned_past_one",
    );
    git(dir, &["commit", "-qam", "yaw adds"]);
}

const OURS: [&str; 9] = [
    "CHISEL_PROJECT_DIR",
    "CHISEL_STORAGE_DIR",
    "CHISEL_TOOLS",
    "CHISEL_DISABLE",
    "CHISEL_MCP_WAIT_SECS",
    "CHISEL_JOB_PACE_MS",
    "MEM_HARNESS",
    "MEM_HARNESS_TOOL_PREFIX",
    "CHISEL_JOB_TIME_LIMIT_SECS",
];

/// The CLI in `dir` with `--json`: its reply.
fn cli(dir: &Path, args: &[&str]) -> Value {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_chisel"));
    cmd.arg("--json").args(args).current_dir(dir);
    for k in OURS {
        cmd.env_remove(k);
    }
    let out = cmd.output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{args:?}: {text} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    json_of(&text)
}

fn json_of(text: &str) -> Value {
    json::parse(text.trim()).unwrap_or_else(|e| panic!("{e:?}: {text}"))
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(|x| x.as_str()).unwrap_or("")
}

/// Test ids in a reply (a list, or `items`).
fn test_ids(v: &Value) -> Vec<String> {
    v.as_array()
        .or_else(|| v.get("items").and_then(|i| i.as_array()))
        .map(|rows| {
            rows.iter()
                .map(|r| s(r, "test_id").to_string())
                .filter(|t| !t.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn short(sha: &str) -> &str {
    &sha[..10]
}

/// A stdio MCP server started in `dir`, kept for several calls.
struct Server {
    child: Child,
    stdin: ChildStdin,
    out: BufReader<ChildStdout>,
    next: i64,
}

impl Server {
    fn start(dir: &Path, vars: &[(&str, &str)]) -> Server {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_chisel"));
        cmd.arg("serve-mcp").current_dir(dir);
        for k in OURS {
            cmd.env_remove(k);
        }
        for (k, v) in vars {
            cmd.env(k, v);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        Server {
            child,
            stdin,
            out,
            next: 1,
        }
    }

    /// `tools/call`: (the reply's `result`, its `next_steps`).
    fn call(&mut self, name: &str, args: &str) -> (Value, Vec<Value>) {
        let id = self.next;
        self.next += 1;
        writeln!(
            self.stdin,
            r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"{name}","arguments":{args}}}}}"#
        )
        .unwrap();
        self.stdin.flush().unwrap();
        let reply = loop {
            let mut line = String::new();
            assert!(self.out.read_line(&mut line).unwrap() > 0, "server closed");
            let msg = json_of(&line);
            if msg.get("id").and_then(|v| v.as_i64()) == Some(id) {
                break msg.get("result").cloned().unwrap_or(msg);
            }
        };
        let text = reply
            .get("content")
            .and_then(|c| c.as_array())
            .and_then(|a| a.first())
            .map(|c| s(c, "text").to_string())
            .unwrap_or_default();
        let body = json_of(&text);
        let result = body.get("result").cloned().unwrap_or(body.clone());
        let steps = body
            .get("next_steps")
            .and_then(|v| v.as_array())
            .map(|a| a.to_vec())
            .unwrap_or_default();
        (result, steps)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn a_read_call_after_a_commit_brings_the_map_up_to_date_and_says_how_old_it_was() {
    let dir = repo();
    let analysed = git(&dir, &["rev-parse", "HEAD"]);
    cli(&dir, &["analyze"]);
    commit_yaw_change(&dir);
    let head = git(&dir, &["rev-parse", "HEAD"]);

    // Told not to refresh: the old map answers, and says how old it is.
    let old = cli(&dir, &["suggest-tests", "src/geom.rs", "--no-auto-update"]);
    let age = s(&old, "map_age");
    assert!(
        age.contains(&format!("analysed at {}", short(&analysed)))
            && age.contains(&format!("HEAD {}", short(&head)))
            && age.contains("1 commit behind"),
        "{old:?}"
    );
    assert!(
        !test_ids(&old).iter().any(|t| t.ends_with(":yaw_of_zero")),
        "{old:?}"
    );

    // The next read call refreshes the map first: the new test is named.
    let fresh = cli(&dir, &["suggest-tests", "src/geom.rs"]);
    let refreshed = s(&fresh, "map_refreshed");
    assert!(
        refreshed.starts_with(&format!(
            "the map was analysed at {}, HEAD {}, 1 commit behind; brought up to date in ",
            short(&analysed),
            short(&head)
        )) && refreshed.contains("1 commits read"),
        "{fresh:?}"
    );
    assert!(fresh.get("map_age").is_none(), "{fresh:?}");
    assert!(
        test_ids(&fresh).contains(&"tests/t.rs:yaw_of_zero".to_string()),
        "{fresh:?}"
    );

    // A current map adds nothing.
    let again = cli(&dir, &["suggest-tests", "src/geom.rs"]);
    assert!(
        again.get("map_refreshed").is_none() && again.get("map_age").is_none(),
        "{again:?}"
    );
    let ready = cli(&dir, &["ready"]);
    assert_eq!(s(&ready, "state"), "ready", "{ready:?}");
    assert!(!s(&ready, "summary").contains("behind"), "{ready:?}");
}

#[test]
fn ready_calls_a_map_behind_head_ready_with_how_far_and_no_fix() {
    let dir = repo();
    cli(&dir, &["analyze"]);
    let analysed = git(&dir, &["rev-parse", "HEAD"]);
    commit_yaw_change(&dir);
    edit(&dir.join("src/shapes.rs"), "w * h", "h * w");
    git(&dir, &["commit", "-qam", "area"]);
    let head = git(&dir, &["rev-parse", "HEAD"]);
    let ready = cli(&dir, &["ready"]);
    // The shape an older Mem-Harness reads: these six keys, state one it knows.
    for key in ["tool", "version", "ready", "state", "summary", "fix"] {
        assert!(ready.get(key).is_some(), "{key}: {ready:?}");
    }
    assert_eq!(
        (
            s(&ready, "state"),
            ready.get("ready").and_then(|v| v.as_bool()),
            ready.get("fix")
        ),
        ("ready", Some(true), Some(&Value::Null)),
        "{ready:?}"
    );
    assert!(
        s(&ready, "summary").ends_with(&format!(
            "; analysed at {}, HEAD {}, 2 commits behind, the next read call brings it up to date",
            short(&analysed),
            short(&head)
        )),
        "{ready:?}"
    );
    assert!(s(&ready, "summary").chars().count() <= 200, "{ready:?}");
    // `update` records the HEAD it brought the map to: ready is plain ready after it.
    cli(&dir, &["update"]);
    let after = cli(&dir, &["ready"]);
    assert!(!s(&after, "summary").contains("behind"), "{after:?}");
}

#[test]
fn the_refresh_reads_every_commit_in_between_a_merged_branchs_older_ones_too() {
    let dir = repo();
    cli(&dir, &["analyze"]);
    // A lane's commit, made before main's next one, merged after it.
    git(&dir, &["checkout", "-q", "-b", "lane"]);
    edit(&dir.join("src/shapes.rs"), "w * h", "h * w");
    git_at(
        &dir,
        "2024-03-02T00:00:00+00:00",
        &["commit", "-qam", "lane swaps area"],
    );
    git(&dir, &["checkout", "-q", "main"]);
    edit(&dir.join("src/geom.rs"), "x * 2.0", "x + x");
    git_at(
        &dir,
        "2024-03-05T00:00:00+00:00",
        &["commit", "-qam", "main yaw"],
    );
    cli(&dir, &["update"]);
    git_at(
        &dir,
        "2024-03-06T00:00:00+00:00",
        &["merge", "-q", "--no-ff", "-m", "merge lane", "lane"],
    );
    let history = cli(&dir, &["history", "src/shapes.rs"]);
    let text = format!("{history:?}");
    assert!(text.contains("lane swaps area"), "{text}");
    assert!(history.get("map_refreshed").is_some(), "{history:?}");
}

#[test]
fn a_read_scoped_to_one_folder_refreshes_the_whole_map() {
    let dir = repo();
    cli(&dir, &["analyze"]);
    edit(&dir.join("src/geom.rs"), "x * 2.0", "x + x");
    let risk = cli(&dir, &["risk-map", "--directory", "src", "--auto-update"]);
    assert!(risk.get("status").is_none(), "{risk:?}");
    let ready = cli(&dir, &["ready"]);
    assert!(
        s(&ready, "summary").starts_with("4 code files,")
            && s(&ready, "summary").contains(" 4 test units,"),
        "tests/t.rs stays in the map: {ready:?}"
    );
}

#[test]
fn under_mcp_a_catch_up_longer_than_the_wait_answers_from_the_old_map_and_names_the_job() {
    let dir = repo();
    cli(&dir, &["analyze"]);
    commit_yaw_change(&dir);
    let mut server = Server::start(
        &dir,
        &[
            ("CHISEL_MCP_WAIT_SECS", "0"),
            ("CHISEL_JOB_PACE_MS", "1500"),
            ("MEM_HARNESS", "1"),
            ("MEM_HARNESS_TOOL_PREFIX", "chisel_"),
        ],
    );
    let (old, steps) = server.call("suggest_tests", r#"{"file_path":"src/geom.rs"}"#);
    let age = s(&old, "map_age");
    assert!(
        age.contains("1 commit behind; update job ")
            && age.contains("this answer is from the old map")
            && age.contains("Call chisel_job_status with job_id "),
        "{old:?}"
    );
    let job = s(&old, "auto_update_job_id").to_string();
    assert!(age.contains(&job) && !job.is_empty(), "{old:?}");
    assert_eq!(s(&steps[0], "tool"), "chisel_job_status", "{steps:?}");
    let (done, _) = server.call(
        "job_status",
        &format!(r#"{{"job_id":"{job}","waitSeconds":120}}"#),
    );
    assert_eq!(s(&done, "status"), "completed", "{done:?}");
    let (fresh, _) = server.call("suggest_tests", r#"{"file_path":"src/geom.rs"}"#);
    assert!(
        fresh.get("map_age").is_none() && fresh.get("map_refreshed").is_none(),
        "{fresh:?}"
    );
    assert!(
        test_ids(&fresh).contains(&"tests/t.rs:yaw_of_zero".to_string()),
        "{fresh:?}"
    );
}

#[test]
fn a_lane_worktree_is_answered_at_its_own_head_while_mains_map_is_behind() {
    let dir = repo();
    cli(&dir, &["analyze"]);
    // main moves on after the analysis: its map is behind.
    edit(
        &dir.join("src/lib.rs"),
        "pub mod shapes;",
        "pub mod shapes;\n",
    );
    git(&dir, &["commit", "-qam", "lib newline"]);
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
    // The lane adds a test, changes a function (yaw) and deletes one (perimeter, with its test).
    edit(&wt.join("src/geom.rs"), "x * 2.0", "x + x");
    edit(
        &wt.join("src/shapes.rs"),
        "\n\npub fn perimeter(w: f32, h: f32) -> f32 {\n    2.0 * (w + h)\n}\n",
        "\n",
    );
    let tests = TESTS
        .replace(
            "use sample::shapes::{area, perimeter};",
            "use sample::shapes::area;",
        )
        .replace(
            "#[test]\nfn perimeter_adds() {\n    assert_eq!(perimeter(2.0, 3.0), 10.0);\n}\n",
            "#[test]\nfn area_of_a_square() {\n    assert_eq!(area(3.0, 3.0), 9.0);\n}\n",
        );
    fs::write(wt.join("tests/t.rs"), tests).unwrap();
    git(
        &wt,
        &[
            "commit",
            "-qam",
            "lane: yaw adds, square test, no perimeter",
        ],
    );
    let wt_arg = wt.to_string_lossy().replace('\\', "\\\\");
    let mut server = Server::start(&dir, &[]);
    // A folder-scoped read first: the overlay it leaves behind must still hold the whole tree.
    let (_, _) = server.call(
        "risk_map",
        &format!(r#"{{"directory":"src","worktree_root":"{wt_arg}"}}"#),
    );
    let (suggested, _) = server.call(
        "suggest_tests",
        &format!(r#"{{"file_path":"src/geom.rs","worktree_root":"{wt_arg}"}}"#),
    );
    assert!(
        test_ids(&suggested).contains(&"tests/t.rs:yaw_doubles".to_string()),
        "{suggested:?}"
    );
    let (diff, _) = server.call("diff_impact", &format!(r#"{{"worktree_root":"{wt_arg}"}}"#));
    let ids = test_ids(&diff);
    for want in [
        "tests/t.rs:area_of_a_square",
        "tests/t.rs:yaw_doubles",
        "tests/t.rs:aligned_past_one",
    ] {
        assert!(ids.contains(&want.to_string()), "{want}: {diff:?}");
    }
    assert!(
        !ids.contains(&"tests/t.rs:perimeter_adds".to_string()),
        "the deleted test is gone on the branch: {diff:?}"
    );
    assert!(
        diff.get("map_age").is_none() && diff.get("map_refreshed").is_none(),
        "the overlay is at the worktree's HEAD, and main's age is not the lane's: {diff:?}"
    );
    // Another lane commit: the next answer follows it.
    edit(&wt.join("src/shapes.rs"), "w * h", "h * w");
    git(&wt, &["commit", "-qam", "lane: area"]);
    let (next, _) = server.call("diff_impact", &format!(r#"{{"worktree_root":"{wt_arg}"}}"#));
    let ids = test_ids(&next);
    assert!(
        ids.contains(&"tests/t.rs:area_multiplies".to_string()),
        "{next:?}"
    );
    assert!(next.get("map_age").is_none(), "{next:?}");
}
