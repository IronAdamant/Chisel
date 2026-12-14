//! `chisel capture`, `chisel issues --brief` and `chisel hook-install`: the zero-token side of
//! issue logging, run by Claude Code hooks.
//!
//! `capture` reads test output on stdin (or a PostToolUse hook payload with `--hook`), records
//! results and issues, prints one line only when an issue is new, reopened or fixed, and always
//! exits 0. Non-test commands and projects without a snapshot return before any work.

use crate::cli::Args;
use crate::engine::Engine;
use crate::json::{self, Value};
use crate::test_output::{is_test_command, parse};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub const CAPTURE_HOOK: &str = "chisel capture --hook";
pub const BRIEF_HOOK: &str = "chisel issues --brief";

fn storage(project: &Path, args: &Args) -> PathBuf {
    args.storage_dir
        .clone()
        .unwrap_or_else(|| project.join(".chisel"))
}

/// Convert a `file://` URI to a local filesystem path (handles both Unix
/// `file:///Users/...` and Windows `file:///C:/...`).
fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file:///")?;
    let bytes = rest.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        Some(PathBuf::from(rest))
    } else {
        Some(PathBuf::from(format!("/{rest}")))
    }
}

/// Extract a referenced full-output `file://` path from an AGY truncation notice.
fn agy_truncated_file(content: &str) -> Option<PathBuf> {
    const MARKER: &str = "in a file at file://";
    let start = content.find(MARKER)? + "in a file at ".len();
    let tail = &content[start..];
    let end = tail
        .find(|c: char| c.is_whitespace())
        .unwrap_or(tail.len());
    let uri = tail[..end].trim_end_matches('.');
    file_uri_to_path(uri)
}

/// Strip the leading `Command exited with code ...\n\nCommand output:\n` header if present.
fn strip_command_output_header(content: String) -> String {
    if let Some(idx) = content.find("\nCommand output:\n") {
        return content[idx + "\nCommand output:\n".len()..].to_string();
    }
    if let Some(idx) = content.find("\r\nCommand output:\r\n") {
        return content[idx + "\r\nCommand output:\r\n".len()..].to_string();
    }
    content
}

/// Extract the output of step `step_idx` from AGY's step output file (`../steps/<idx>/output.txt`)
/// or `transcript.jsonl` (falling back to sibling `transcript_full.jsonl` when `truncated_fields`
/// includes `"content"`, or a referenced `file://` output file when the tool output was truncated).
fn agy_step_output(transcript: &Path, step_idx: i64) -> Option<String> {
    // AGY writes the complete, untruncated command output to `.system_generated/steps/<idx>/output.txt`
    // next to `.system_generated/logs/transcript.jsonl`. Prefer it when present so large test runs
    // whose transcript entries have their middle truncated are still parsed in full.
    if let Some(step_file) = transcript
        .parent()
        .and_then(|p| p.parent())
        .map(|p| p.join("steps").join(step_idx.to_string()).join("output.txt"))
    {
        if let Ok(text) = std::fs::read_to_string(&step_file) {
            return Some(strip_command_output_header(text));
        }
    }

    let find_step = |path: &Path| -> Option<(String, bool)> {
        let text = std::fs::read_to_string(path).ok()?;
        let needle = format!("\"step_index\":{step_idx}");
        let needle_sp = format!("\"step_index\": {step_idx}");
        for line in text.lines().rev() {
            if !line.contains(&needle) && !line.contains(&needle_sp) {
                continue;
            }
            let Ok(v) = json::parse(line) else {
                continue;
            };
            if v.get("step_index").and_then(|s| s.as_i64()) != Some(step_idx) {
                continue;
            }
            let content = v
                .get("content")
                .and_then(|c| c.as_str())
                .unwrap_or("")
                .to_string();
            let truncated = v
                .get("truncated_fields")
                .and_then(|a| a.as_array())
                .is_some_and(|arr| arr.iter().any(|f| f.as_str() == Some("content")));
            return Some((content, truncated));
        }
        None
    };

    let (mut content, truncated) = find_step(transcript)?;
    if truncated {
        let full = transcript.with_file_name("transcript_full.jsonl");
        if let Some((full_content, _)) = find_step(&full) {
            content = full_content;
        }
    }
    if let Some(full_path) = agy_truncated_file(&content) {
        if let Ok(full_text) = std::fs::read_to_string(&full_path) {
            content = full_text;
        }
    }
    Some(strip_command_output_header(content))
}

/// Command, output, project dir, and whether the payload came from AGY.
/// `None` unless the tool call is a shell command (`Bash`, `PowerShell`, or AGY `run_command`).
fn from_hook(payload: &str) -> Option<(String, String, Option<PathBuf>, bool)> {
    let doc = json::parse(payload).ok()?;
    // Antigravity (AGY) camelCase PostToolUse payload.
    if let Some(tc) = doc.get("toolCall") {
        if tc.get("name").and_then(|v| v.as_str()) != Some("run_command") {
            return None;
        }
        let command = tc
            .get("args")
            .and_then(|a| a.get("CommandLine").or_else(|| a.get("command")))
            .and_then(|v| v.as_str())?
            .to_string();
        let cwd = doc
            .get("cwd")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                doc.get("workspacePaths")
                    .and_then(|a| a.as_array())
                    .and_then(|arr| arr.first())
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
            })
            .map(PathBuf::from);
        let transcript = doc
            .get("transcriptPath")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)?;
        let step_idx = doc.get("stepIdx").and_then(|v| v.as_i64())?;
        let output = agy_step_output(&transcript, step_idx)?;
        return Some((command, output, cwd, true));
    }

    let tool = doc.get("tool_name").and_then(|v| v.as_str())?;
    if tool != "Bash" && tool != "PowerShell" {
        return None;
    }
    let command = doc
        .get("tool_input")
        .and_then(|t| t.get("command"))
        .and_then(|v| v.as_str())?
        .to_string();
    let response = doc.get("tool_response");
    let text = |key: &str| {
        response
            .and_then(|r| r.get(key))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    let mut output = text("stdout");
    let err = text("stderr");
    if !err.is_empty() {
        output.push('\n');
        output.push_str(&err);
    }
    if output.is_empty() {
        output = text("output");
    }
    let cwd = doc.get("cwd").and_then(|v| v.as_str()).map(PathBuf::from);
    Some((command, output, cwd, false))
}

fn is_agy_hook_payload(payload: &str) -> bool {
    json::parse(payload)
        .ok()
        .is_some_and(|d| d.get("hookEventName").is_some() || d.get("toolCall").is_some())
}

/// The line to show, or `None` when nothing new happened. Errors are swallowed: a hook must
/// never disturb the session.
fn capture_inner(args: &Args, input: String) -> Option<String> {
    let (command, output, project) = if args.hook {
        let (command, output, cwd, _) = from_hook(&input)?;
        let project = cwd
            .map(|dir| crate::engine::git_root(&dir).unwrap_or(dir))
            .unwrap_or_else(|| args.project_dir.clone());
        (command, output, project)
    } else {
        (
            args.capture_command.clone().unwrap_or_default(),
            input,
            args.project_dir.clone(),
        )
    };
    if (args.hook || !command.is_empty()) && !is_test_command(&command) {
        return None;
    }
    let store = storage(&project, args);
    if !store.join("store").is_file() {
        return None;
    }
    let parsed = parse(&output, Some(&project));
    if parsed.outcomes.is_empty()
        && parsed.passed_files.is_empty()
        && parsed.passed_packages.is_empty()
    {
        if !args.hook && parsed.zero_tests && !parsed.runners.is_empty() {
            return Some("chisel: 0 tests executed (denominator honesty violation)".into());
        }
        return None;
    }
    // A broken snapshot must not make the hook silently inert: say so in one line.
    let mut engine = match Engine::open(&project, Some(&store)) {
        Ok(engine) => engine,
        Err(e) => return Some(unreadable(&e)),
    };
    match engine.capture(&parsed, &command, true) {
        Ok(summary) => summary.line(),
        Err(e) => Some(format!(
            "chisel: test results not recorded ({}); run `chisel analyze` if this repeats",
            short_reason(&e)
        )),
    }
}

fn short_reason(e: &str) -> String {
    e.lines().next().unwrap_or(e).chars().take(120).collect()
}

/// The one line for a snapshot that exists but cannot be loaded.
fn unreadable(e: &str) -> String {
    format!(
        "chisel: snapshot unreadable ({}); run `chisel analyze` to rebuild it",
        short_reason(e)
    )
}

/// `chisel capture`. Always 0 in `--hook` and plain text mode; with `--json` (non-hook),
/// emits structured denominator counts + Contract 1 `tool_ledger` and fails closed (exit 1) when
/// zero tests executed, skipped tests tripped denominator honesty, or failures occurred.
pub fn capture_cmd(args: &Args) -> i32 {
    // Reading stdin waits for the test run that is piping into it; time only Chisel's work.
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    if !args.hook && args.json {
        let command = args.capture_command.clone().unwrap_or_default();
        let project = args.project_dir.clone();
        let parsed = parse(&input, Some(&project));
        let mut recorded = None;
        let store = storage(&project, args);
        if store.join("store").is_file()
            && (!parsed.outcomes.is_empty()
                || !parsed.passed_files.is_empty()
                || !parsed.passed_packages.is_empty())
        {
            if let Ok(mut engine) = Engine::open(&project, Some(&store)) {
                if let Ok(summary) = engine.capture(&parsed, &command, true) {
                    recorded = Some(summary.recorded);
                }
            }
        }
        let report = parsed.capture_report_json(&command, None, recorded);
        println!("{}", json::to_string_pretty(&report).unwrap_or_default());
        // Exit code must match Contract 1 `tool_ledger[*].status`: any failure or denominator
        // honesty violation (`executed == 0` or `skipped > 0`) fails closed with exit 1.
        return if parsed.zero_tests || parsed.failed > 0 || parsed.skipped > 0 {
            1
        } else {
            0
        };
    }
    let start = Instant::now();
    std::panic::set_hook(Box::new(|_| {}));
    let agy_mode =
        args.hook && (args.host.eq_ignore_ascii_case("agy") || is_agy_hook_payload(&input));
    let line = std::panic::catch_unwind(|| capture_inner(args, input))
        .ok()
        .flatten();
    if agy_mode {
        // AGY PostToolUse uses strict protojson and only accepts `{}` or `overwriteResult`.
        println!("{{}}");
    } else if let Some(line) = line {
        if args.hook {
            let out = Value::object(vec![(
                "hookSpecificOutput".into(),
                Value::object(vec![
                    ("hookEventName".into(), Value::String("PostToolUse".into())),
                    ("additionalContext".into(), Value::String(line)),
                ]),
            )]);
            println!("{}", json::to_string(&out).unwrap_or_default());
        } else {
            println!("{line}");
        }
    }
    if std::env::var_os("CHISEL_CAPTURE_TIMING").is_some() {
        eprintln!("chisel capture: {} ms", start.elapsed().as_millis());
    }
    0
}

/// `chisel issues --brief`: at most two lines for a SessionStart hook; nothing when all is well.
/// With `--host agy`, reads workspace `cwd` from AGY stdin and emits AGY `injectSteps` JSON.
pub fn brief(args: &Args) -> i32 {
    let agy_mode = args.host.eq_ignore_ascii_case("agy");
    let mut project = args.project_dir.clone();
    if agy_mode {
        let mut stdin = String::new();
        let _ = std::io::stdin().read_to_string(&mut stdin);
        if let Ok(doc) = json::parse(&stdin) {
            if let Some(cwd) = doc
                .get("cwd")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    doc.get("workspacePaths")
                        .and_then(|a| a.as_array())
                        .and_then(|arr| arr.first())
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                })
            {
                let dir = PathBuf::from(cwd);
                project = crate::engine::git_root(&dir).unwrap_or(dir);
            }
        }
    }
    std::panic::set_hook(Box::new(|_| {}));
    let lines = std::panic::catch_unwind(|| {
        let store = storage(&project, args);
        if !store.join("store").is_file() {
            return Vec::new();
        }
        match Engine::open(&project, Some(&store)) {
            Ok(mut engine) => engine.issues_brief(),
            Err(e) => vec![unreadable(&e)],
        }
    })
    .unwrap_or_default();
    if agy_mode {
        if lines.is_empty() {
            println!("{{}}");
        } else {
            let out = Value::object(vec![(
                "injectSteps".into(),
                Value::Array(vec![Value::object(vec![(
                    "systemMessage".into(),
                    Value::object(vec![(
                        "systemMessage".into(),
                        Value::String(lines.join("\n")),
                    )]),
                )])]),
            )]);
            println!("{}", json::to_string(&out).unwrap_or_else(|_| "{}".into()));
        }
        return 0;
    }
    for line in lines {
        println!("{line}");
    }
    0
}

/// The hooks block for AGY's `.agents/hooks.json`, calling `program`.
pub fn agy_hook_settings(program: &str) -> Value {
    let hook = |cmd: String| {
        Value::object(vec![
            ("type".into(), Value::String("command".into())),
            ("command".into(), Value::String(cmd)),
        ])
    };
    Value::object(vec![(
        "chisel".into(),
        Value::object(vec![
            (
                "PostToolUse".into(),
                Value::Array(vec![Value::object(vec![
                    ("matcher".into(), Value::String("run_command".into())),
                    (
                        "hooks".into(),
                        Value::Array(vec![hook(format!("{program} capture --hook --host agy"))]),
                    ),
                ])]),
            ),
            (
                "SessionStart".into(),
                Value::Array(vec![hook(format!("{program} issues --brief --host agy"))]),
            ),
        ]),
    )])
}

/// The hooks block for `.claude/settings.json`, calling `program`.
pub fn hook_settings(program: &str) -> Value {
    let hook = |cmd: String| {
        Value::object(vec![
            ("type".into(), Value::String("command".into())),
            ("command".into(), Value::String(cmd)),
        ])
    };
    Value::object(vec![(
        "hooks".into(),
        Value::object(vec![
            (
                "PostToolUse".into(),
                Value::Array(vec![Value::object(vec![
                    ("matcher".into(), Value::String("Bash".into())),
                    (
                        "hooks".into(),
                        Value::Array(vec![hook(format!("{program} capture --hook"))]),
                    ),
                ])]),
            ),
            (
                "SessionStart".into(),
                Value::Array(vec![Value::object(vec![(
                    "hooks".into(),
                    Value::Array(vec![hook(format!("{program} issues --brief"))]),
                )])]),
            ),
        ]),
    )])
}

/// Add Chisel's hooks to a settings document, keeping everything else. Idempotent.
pub fn merge_hooks(settings: &mut Value, program: &str) {
    let wanted = hook_settings(program);
    if settings.get("hooks").and_then(|h| h.as_object()).is_none() {
        settings.insert("hooks", Value::object(vec![]));
    }
    let Some(hooks) = settings.get_mut("hooks") else {
        return;
    };
    for event in ["PostToolUse", "SessionStart"] {
        let entry = wanted
            .get("hooks")
            .and_then(|h| h.get(event))
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .cloned()
            .unwrap_or(Value::Null);
        let command = entry
            .get("hooks")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|h| h.get("command"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let marker = if event == "PostToolUse" {
            " capture --hook"
        } else {
            " issues --brief"
        };
        if hooks.get(event).and_then(|v| v.as_array()).is_none() {
            hooks.insert(event, Value::Array(Vec::new()));
        }
        let Some(list) = hooks.get_mut(event).and_then(|v| v.as_array_mut()) else {
            continue;
        };
        let present = list.iter().any(|e| {
            e.get("hooks").and_then(|v| v.as_array()).is_some_and(|hs| {
                hs.iter().any(|h| {
                    h.get("command")
                        .and_then(|c| c.as_str())
                        .is_some_and(|c| c.contains("chisel") && c.ends_with(marker))
                })
            })
        });
        if !present && !command.is_empty() {
            list.push(entry);
        }
    }
}

/// `chisel hook-install [--host claude|agy] [--write]`: print the hooks; with `--write`,
/// merge them into `.claude/settings.local.json` (or `.agents/hooks.json` for `--host agy`).
pub fn hook_install(args: &Args) -> Result<i32, String> {
    if args.host.eq_ignore_ascii_case("agy") {
        if !args.write {
            println!(
                "{}",
                json::to_string_pretty(&agy_hook_settings("chisel")).map_err(|e| e.message)?
            );
            println!("Add this to .agents/hooks.json (or ~/.gemini/config/hooks.json), or run `chisel hook-install --host agy --write` to merge it into .agents/hooks.json with this binary's path.");
            return Ok(0);
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let exe = exe.to_string_lossy().replace('\\', "/");
        let program = if exe.contains(' ') {
            format!("\"{exe}\"")
        } else {
            exe
        };
        let dir = args.project_dir.join(".agents");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join("hooks.json");
        let mut root = match std::fs::read_to_string(&path) {
            Ok(text) => json::parse(&text).map_err(|e| {
                format!(
                    "{} is not valid JSON ({}); fix it or move it aside",
                    path.display(),
                    e.message
                )
            })?,
            Err(_) => Value::object(vec![]),
        };
        let agy = agy_hook_settings(&program);
        if let Some(entry) = agy.get("chisel").cloned() {
            root.insert("chisel", entry);
        }
        std::fs::write(
            &path,
            json::to_string_pretty(&root).map_err(|e| e.message)? + "\n",
        )
        .map_err(|e| e.to_string())?;
        println!(
            "Wrote Chisel's AGY PostToolUse and SessionStart hooks to {}",
            path.display()
        );
        return Ok(0);
    }
    if !args.write {
        println!(
            "{}",
            json::to_string_pretty(&hook_settings("chisel")).map_err(|e| e.message)?
        );
        println!("Add this to .claude/settings.json, or run `chisel hook-install --write` to merge it into .claude/settings.local.json with this binary's path. Run `chisel analyze` once so captures have a snapshot.");
        return Ok(0);
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = exe.to_string_lossy().replace('\\', "/");
    let program = if exe.contains(' ') {
        format!("\"{exe}\"")
    } else {
        exe
    };
    let dir = args.project_dir.join(".claude");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("settings.local.json");
    let mut settings = match std::fs::read_to_string(&path) {
        Ok(text) => json::parse(&text).map_err(|e| {
            format!(
                "{} is not valid JSON ({}); fix it or move it aside",
                path.display(),
                e.message
            )
        })?,
        Err(_) => Value::object(vec![]),
    };
    merge_hooks(&mut settings, &program);
    std::fs::write(
        &path,
        json::to_string_pretty(&settings).map_err(|e| e.message)? + "\n",
    )
    .map_err(|e| e.to_string())?;
    println!(
        "Wrote Chisel's PostToolUse and SessionStart hooks to {}",
        path.display()
    );
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_payload_only_for_bash() {
        let payload = r#"{"session_id":"s","cwd":"C:/work/proj","hook_event_name":"PostToolUse","tool_name":"Bash","tool_input":{"command":"cargo test"},"tool_response":{"stdout":"test a ... ok","stderr":"","interrupted":false}}"#;
        let (cmd, out, cwd, agy) = from_hook(payload).unwrap();
        assert_eq!(
            (cmd.as_str(), out.as_str(), cwd.unwrap(), agy),
            (
                "cargo test",
                "test a ... ok",
                PathBuf::from("C:/work/proj"),
                false
            )
        );
        assert!(from_hook(r#"{"tool_name":"Edit","tool_input":{}}"#).is_none());
    }

    #[test]
    fn agy_hook_payload_reads_transcript_and_full_fallback() {
        let dir = std::env::temp_dir().join(format!("chisel-agy-hook-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let tr = dir.join("transcript.jsonl");
        let full = dir.join("transcript_full.jsonl");
        std::fs::write(
            &tr,
            "{\"step_index\":7,\"type\":\"GENERIC\",\"content\":\"short\",\"truncated_fields\":[\"content\"]}\n",
        )
        .unwrap();
        std::fs::write(
            &full,
            "{\"step_index\":7,\"type\":\"GENERIC\",\"content\":\"Command exited with code 1.\\n\\nCommand output:\\ntest foo ... FAILED\"}\n",
        )
        .unwrap();
        let payload = json::to_string(&Value::object(vec![
            ("hookEventName".into(), Value::String("PostToolUse".into())),
            ("cwd".into(), Value::String("C:/work/proj".into())),
            (
                "transcriptPath".into(),
                Value::String(tr.to_string_lossy().into_owned()),
            ),
            ("stepIdx".into(), Value::Int(7)),
            (
                "toolCall".into(),
                Value::object(vec![
                    ("name".into(), Value::String("run_command".into())),
                    (
                        "args".into(),
                        Value::object(vec![(
                            "CommandLine".into(),
                            Value::String("cargo test".into()),
                        )]),
                    ),
                ]),
            ),
        ]))
        .unwrap();
        let (cmd, out, cwd, agy) = from_hook(&payload).unwrap();
        assert_eq!(cmd, "cargo test");
        assert_eq!(out, "test foo ... FAILED");
        assert_eq!(cwd, Some(PathBuf::from("C:/work/proj")));
        assert!(agy);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn agy_hook_payload_prefers_step_output_file_when_present() {
        let dir = std::env::temp_dir().join(format!("chisel-agy-stepfile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let logs = dir.join("logs");
        let step_dir = dir.join("steps").join("42");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::create_dir_all(&step_dir).unwrap();
        let tr = logs.join("transcript.jsonl");
        std::fs::write(
            &tr,
            "{\"step_index\":42,\"type\":\"GENERIC\",\"content\":\"The tool's output was truncated.\"}\n",
        )
        .unwrap();
        std::fs::write(
            step_dir.join("output.txt"),
            "Command exited with code 1.\r\n\r\nCommand output:\r\ntest bar ... FAILED\r\n",
        )
        .unwrap();
        let payload = json::to_string(&Value::object(vec![
            ("hookEventName".into(), Value::String("PostToolUse".into())),
            ("cwd".into(), Value::String("/Users/dev/proj".into())),
            (
                "transcriptPath".into(),
                Value::String(tr.to_string_lossy().into_owned()),
            ),
            ("stepIdx".into(), Value::Int(42)),
            (
                "toolCall".into(),
                Value::object(vec![
                    ("name".into(), Value::String("run_command".into())),
                    (
                        "args".into(),
                        Value::object(vec![(
                            "CommandLine".into(),
                            Value::String("cargo test".into()),
                        )]),
                    ),
                ]),
            ),
        ]))
        .unwrap();
        let (cmd, out, cwd, agy) = from_hook(&payload).unwrap();
        assert_eq!(cmd, "cargo test");
        assert_eq!(out, "test bar ... FAILED\r\n");
        assert_eq!(cwd, Some(PathBuf::from("/Users/dev/proj")));
        assert!(agy);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn agy_hook_payload_follows_file_uri_in_truncated_transcript() {
        let dir = std::env::temp_dir().join(format!("chisel-agy-uri-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let out_file = dir.join("full_out.txt");
        std::fs::write(
            &out_file,
            "Command exited with code 0.\n\nCommand output:\ntest baz ... ok\n",
        )
        .unwrap();
        let uri_path = out_file.to_string_lossy().replace('\\', "/");
        let uri = if uri_path.starts_with('/') {
            format!("file://{uri_path}")
        } else {
            format!("file:///{uri_path}")
        };
        let tr = dir.join("transcript.jsonl");
        let entry = json::to_string(&Value::object(vec![
            ("step_index".into(), Value::Int(9)),
            (
                "content".into(),
                Value::String(format!(
                    "The tool's output was truncated. You can find the full output in a file at {uri}.\n\nPreview"
                )),
            ),
        ]))
        .unwrap();
        std::fs::write(&tr, format!("{entry}\n")).unwrap();
        let out = agy_step_output(&tr, 9).unwrap();
        assert_eq!(out, "test baz ... ok\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn issues_brief_bypasses_no_project_guard() {
        let dir = std::env::temp_dir().join(format!("chisel-brief-nogit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut args = crate::cli::parse(&[
            "issues".into(),
            "--brief".into(),
            "--project-dir".into(),
            dir.to_string_lossy().into_owned(),
        ])
        .unwrap();
        args.no_project = Some("No project: outside git".into());
        assert_eq!(crate::cli::run(&args).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merging_hooks_is_idempotent_and_keeps_other_settings() {
        let mut settings = json::parse(r#"{"model":"x","hooks":{"PostToolUse":[{"matcher":"Edit","hooks":[{"type":"command","command":"fmt"}]}]}}"#).unwrap();
        merge_hooks(&mut settings, "chisel");
        merge_hooks(&mut settings, "chisel");
        let text = json::to_string(&settings).unwrap();
        assert_eq!(text.matches("chisel capture --hook").count(), 1, "{text}");
        assert_eq!(text.matches("chisel issues --brief").count(), 1, "{text}");
        assert!(
            text.contains(r#""model":"x""#) && text.contains(r#""command":"fmt""#),
            "{text}"
        );
    }
}
