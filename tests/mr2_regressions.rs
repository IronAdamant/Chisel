//! Meta-Review #2 (`MR2-S-9`, `MR2-L-11`) regression tests for Chisel MCP framing.
//!
//! Verifies:
//! - `4 MiB` max frame cap on both newline-delimited and `Content-Length` MCP frames.
//! - `8 KiB` prefix retention while draining oversized frames + iterative, panic-free
//!   top-level primitive `"id"` extraction (`42 -> 42`, `"s" -> "s"`, `{"obj":1} -> null`).
//! - `-32600` (never `-32700`) error code with matching framing (`newline` vs `Content-Length`)
//!   and session survival for subsequent `ping`.
//! - Fatal `-32600` immediate termination above `MAX_SKIP_BODY_BYTES` (`16 MiB`) with zero DoS hang.

use chisel::json::{self, Value};
use chisel::mcp::{
    extract_oversized_id, MAX_BODY_BYTES, MAX_SKIP_BODY_BYTES, OVERSIZED_ID_PREFIX_BYTES,
};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_repo(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("chisel-mr2-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).unwrap();
    let git = chisel::os_trust::trusted_git_executable().expect("trusted git");
    let run_git = |args: &[&str]| {
        let out = Command::new(&git)
            .args(["-c", "core.fsmonitor=false"])
            .args(args)
            .current_dir(&dir)
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run_git(&["init", "-q", "-b", "main"]);
    run_git(&["config", "user.email", "mr2@example.com"]);
    run_git(&["config", "user.name", "MR2"]);
    run_git(&["config", "core.autocrlf", "false"]);
    fs::write(dir.join("src/lib.rs"), "pub fn a() -> i32 { 1 }\n").unwrap();
    run_git(&["add", "."]);
    run_git(&["commit", "-q", "-m", "init"]);
    dir
}

fn spawn_chisel_mcp(repo: &Path) -> std::process::Child {
    Command::new(env!("CARGO_BIN_EXE_chisel-mcp"))
        .args(["--project-root", &repo.to_string_lossy()])
        .current_dir(repo)
        .env_remove("CHISEL_PROJECT_DIR")
        .env_remove("CHISEL_STORAGE_DIR")
        .env_remove("MEM_HARNESS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn read_cl_frame(reader: &mut BufReader<impl Read>) -> Value {
    let mut len: Option<usize> = None;
    let mut header_count = 0usize;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).unwrap();
        assert!(n > 0, "unexpected EOF waiting for Content-Length headers");
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        header_count += 1;
        if let Some(v) = trimmed.to_ascii_lowercase().strip_prefix("content-length:") {
            len = Some(v.trim().parse::<usize>().unwrap());
        }
    }
    assert!(header_count >= 1, "expected Content-Length header");
    let len = len.expect("missing Content-Length header in reply");
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body).unwrap();
    let text = String::from_utf8(body).unwrap();
    json::parse(&text).unwrap_or_else(|e| panic!("invalid JSON body ({e}): {text:?}"))
}

fn cl_frame(body: &str) -> Vec<u8> {
    format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
}

#[test]
fn mr2_s9_extract_oversized_id_unit_cases() {
    assert_eq!(MAX_BODY_BYTES, 4 * 1024 * 1024);
    assert_eq!(OVERSIZED_ID_PREFIX_BYTES, 8 * 1024);
    assert_eq!(MAX_SKIP_BODY_BYTES, 16 * 1024 * 1024);

    assert_eq!(
        extract_oversized_id(br#"{"jsonrpc":"2.0","id":42,"method":"ping","pad":"aaa"#),
        Some(Value::Int(42))
    );
    assert_eq!(
        extract_oversized_id(br#"{"jsonrpc":"2.0","id":-7,"pad":"aaa"#),
        Some(Value::Int(-7))
    );
    assert_eq!(
        extract_oversized_id(br#"{"jsonrpc":"2.0","id":3.5,"pad":"aaa"#),
        Some(Value::Float(3.5))
    );
    assert_eq!(
        extract_oversized_id(br#"{"jsonrpc":"2.0","id":"req-\"1\"","pad":"aaa"#),
        Some(Value::String("req-\"1\"".into()))
    );
    assert_eq!(
        extract_oversized_id(br#"{"jsonrpc":"2.0","\u0069d":99,"pad":"aaa"#),
        Some(Value::Int(99))
    );

    // Non-primitive, null, non-finite, nested, or truncated IDs must yield None (-> null).
    for raw in [
        &br#"{"jsonrpc":"2.0","id":{"obj":1},"pad":"aaa"#[..],
        br#"{"jsonrpc":"2.0","id":[1,2],"pad":"aaa"#,
        br#"{"jsonrpc":"2.0","id":true,"pad":"aaa"#,
        br#"{"jsonrpc":"2.0","id":false,"pad":"aaa"#,
        br#"{"jsonrpc":"2.0","id":null,"pad":"aaa"#,
        br#"{"jsonrpc":"2.0","id":1e9999,"pad":"aaa"#,
        br#"{"jsonrpc":"2.0","params":{"id":999,"x":1},"pad":"aaa"#,
        br#"{"jsonrpc":"2.0","id":1,"id":{"obj":2},"pad":"aaa"#,
        br#"{"jsonrpc":"2.0","id":"unterminated"#,
        br#"{"jsonrpc":"2.0","id":12345"#,
        br#"{"jsonrpc":"2.0","id":"\x80""#,
    ] {
        assert_eq!(
            extract_oversized_id(raw),
            None,
            "unexpected id for {:?}",
            String::from_utf8_lossy(raw)
        );
    }

    // Truncated multi-byte UTF-8 and backslash-before-multibyte must NEVER panic.
    let mut split_utf8 = br#"{"jsonrpc":"2.0","id":42,"pad":""#.to_vec();
    split_utf8.resize(OVERSIZED_ID_PREFIX_BYTES - 1, b'a');
    split_utf8.extend_from_slice("🦀".as_bytes());
    assert_eq!(extract_oversized_id(&split_utf8), Some(Value::Int(42)));

    let mut split_id_utf8 = br#"{"jsonrpc":"2.0","id":""#.to_vec();
    split_id_utf8.resize(OVERSIZED_ID_PREFIX_BYTES - 1, b'x');
    split_id_utf8.extend_from_slice("€".as_bytes());
    assert_eq!(extract_oversized_id(&split_id_utf8), None);

    let esc_multibyte = "{\"jsonrpc\":\"2.0\",\"id\":\"\\€\",\"pad\":\"a\"}".as_bytes();
    assert_eq!(extract_oversized_id(esc_multibyte), None);

    // Deeply nested prefix must not stack-overflow (iterative scanner).
    let mut deep = br#"{"a":"#.to_vec();
    deep.extend(std::iter::repeat_n(b'[', 4000));
    assert_eq!(extract_oversized_id(&deep), None);
}

#[test]
fn mr2_s9_l11_live_chisel_mcp_newline_oversized_4mib_preserves_id_and_session() {
    let repo = temp_repo("nl-4m");
    let mut child = spawn_chisel_mcp(&repo);
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();

    let pad = "A".repeat(MAX_BODY_BYTES + 512);
    let writer = std::thread::spawn(move || {
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{}}}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":42,"method":"ping","params":{{"pad":"{pad}"}}}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":"str-7","method":"ping","params":{{"pad":"{pad}"}}}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":{{"obj":1}},"method":"ping","params":{{"pad":"{pad}"}}}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","params":{{"id":777,"pad":"{pad}"}},"method":"ping"}}"#
        )
        .unwrap();
        writeln!(stdin, r#"{{"jsonrpc":"2.0","id":99,"method":"ping"}}"#).unwrap();
        stdin.flush().unwrap();
    });

    let mut raw_out = String::new();
    BufReader::new(stdout).read_to_string(&mut raw_out).unwrap();
    writer.join().unwrap();
    let status = child.wait().unwrap();
    assert!(status.success(), "chisel-mcp exited with {status:?}");
    assert!(
        !raw_out.contains("Content-Length"),
        "newline session must not emit Content-Length headers: {raw_out:?}"
    );

    let replies: Vec<Value> = raw_out
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| json::parse(l).unwrap_or_else(|e| panic!("bad json ({e}): {l:?}")))
        .collect();
    assert_eq!(replies.len(), 6, "replies={replies:?}");

    assert_eq!(replies[0].get("id"), Some(&Value::Int(1)));
    assert!(replies[0].get("result").is_some());

    for (idx, expected_id) in [
        (1, Value::Int(42)),
        (2, Value::String("str-7".into())),
        (3, Value::Null),
        (4, Value::Null),
    ] {
        assert_eq!(
            replies[idx].get("id"),
            Some(&expected_id),
            "reply[{idx}] id mismatch: {:?}",
            replies[idx]
        );
        assert_eq!(
            replies[idx]
                .get("error")
                .and_then(|e| e.get("code"))
                .and_then(|v| v.as_i64()),
            Some(-32600),
            "reply[{idx}] must return -32600 (not -32700): {:?}",
            replies[idx]
        );
    }

    assert_eq!(replies[5].get("id"), Some(&Value::Int(99)));
    assert!(replies[5].get("result").is_some());

    let _ = fs::remove_dir_all(&repo);
}

#[test]
fn mr2_s9_l11_live_chisel_mcp_content_length_oversized_and_dos_cap() {
    let repo = temp_repo("cl-4m");

    // 1. Oversized Content-Length (4 MiB < len <= 16 MiB): Content-Length-framed -32600 + session alive.
    let mut child = spawn_chisel_mcp(&repo);
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();

    let pad = "B".repeat(MAX_BODY_BYTES + 256);
    let writer = std::thread::spawn(move || {
        for body in [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#.to_string(),
            format!(r#"{{"jsonrpc":"2.0","id":42,"method":"ping","params":{{"pad":"{pad}"}}}}"#),
            format!(
                r#"{{"jsonrpc":"2.0","id":"cl-str","method":"ping","params":{{"pad":"{pad}"}}}}"#
            ),
            format!(
                r#"{{"jsonrpc":"2.0","id":{{"obj":1}},"method":"ping","params":{{"pad":"{pad}"}}}}"#
            ),
            r#"{"jsonrpc":"2.0","id":100,"method":"ping"}"#.to_string(),
        ] {
            stdin.write_all(&cl_frame(&body)).unwrap();
        }
        stdin.flush().unwrap();
    });

    let mut reader = BufReader::new(stdout);
    let r0 = read_cl_frame(&mut reader);
    let r1 = read_cl_frame(&mut reader);
    let r2 = read_cl_frame(&mut reader);
    let r3 = read_cl_frame(&mut reader);
    let r4 = read_cl_frame(&mut reader);
    writer.join().unwrap();
    let status = child.wait().unwrap();
    assert!(status.success(), "CL session exited with {status:?}");

    assert_eq!(r0.get("id"), Some(&Value::Int(1)));
    assert!(r0.get("result").is_some());
    for (resp, expected_id) in [
        (&r1, Value::Int(42)),
        (&r2, Value::String("cl-str".into())),
        (&r3, Value::Null),
    ] {
        assert_eq!(resp.get("id"), Some(&expected_id), "resp={resp:?}");
        assert_eq!(
            resp.get("error")
                .and_then(|e| e.get("code"))
                .and_then(|v| v.as_i64()),
            Some(-32600),
            "resp={resp:?}"
        );
    }
    assert_eq!(r4.get("id"), Some(&Value::Int(100)));
    assert!(r4.get("result").is_some());

    // 2. Huge Content-Length > MAX_SKIP_BODY_BYTES (16 MiB): MUST return fatal Content-Length
    // -32600 immediately WITHOUT reading body (zero DoS hang even while stdin stays open) and
    // NEVER execute any smuggled follow-up request.
    for huge_header in [
        format!(
            "Content-Length: {}\r\n\r\n",
            MAX_SKIP_BODY_BYTES as u64 + 1_000_000_000
        ),
        "Content-Length: 999999999999999999999999999999\r\n\r\n".to_string(),
        format!(
            "Content-Length: {}\r\n\r\n{{\"jsonrpc\":\"2.0\",\"id\":555,\"method\":\"ping\"}}\n",
            MAX_SKIP_BODY_BYTES + 1
        ),
    ] {
        let started = Instant::now();
        let mut child = spawn_chisel_mcp(&repo);
        let mut stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        stdin.write_all(huge_header.as_bytes()).unwrap();
        stdin.flush().unwrap();
        // Deliberately keep `stdin` open while reading reply and waiting for child exit!
        let mut reader = BufReader::new(stdout);
        let resp = read_cl_frame(&mut reader);
        let mut extra = Vec::new();
        reader.read_to_end(&mut extra).unwrap();
        let status = child.wait().unwrap();
        drop(stdin);

        assert!(
            started.elapsed() < Duration::from_secs(5),
            "huge Content-Length hung for {:?}",
            started.elapsed()
        );
        assert!(
            !status.success(),
            "fatal >MAX_SKIP_BODY must terminate server loop with non-zero exit"
        );
        assert_eq!(resp.get("id"), Some(&Value::Null), "resp={resp:?}");
        assert_eq!(
            resp.get("error")
                .and_then(|e| e.get("code"))
                .and_then(|v| v.as_i64()),
            Some(-32600),
            "resp={resp:?}"
        );
        assert!(
            extra.is_empty(),
            "no smuggled follow-up reply may be emitted after fatal >MAX_SKIP_BODY: {:?}",
            String::from_utf8_lossy(&extra)
        );
    }

    let _ = fs::remove_dir_all(&repo);
}
