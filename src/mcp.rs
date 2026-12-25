//! Stdio MCP framing. Standard clients send one JSON-RPC object per line.
//! Content-Length framing still works for clients that send it.
//! Implements initialize, tools/list, and tools/call.

use crate::engine::Engine;
use crate::json::{self, Value};
use crate::mcp_frame::{read_incoming, FrameError};
use crate::next_steps::compute_next_steps;
use crate::schemas::tool_list_json;
use crate::tool_groups::{Surface, ToolFilter};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub use crate::mcp_frame::{
    extract_oversized_id, read_message, write_message, MAX_BODY_BYTES, MAX_SKIP_BODY_BYTES,
    OVERSIZED_ID_PREFIX_BYTES,
};

/// A call to a hidden tool, with its one-line explanation.
struct DisabledTool(String);

/// How long `analyze` and `update` wait before answering with their `job_id`: until the job
/// ends (its time limit), unless `CHISEL_MCP_WAIT_SECS` sets a number of seconds (0 to 600) for a
/// client with a short call timeout. A call's `waitSeconds` beats both.
pub fn call_budget() -> Duration {
    match std::env::var("CHISEL_MCP_WAIT_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
    {
        Some(secs) => Duration::from_secs(secs.min(600)),
        None => crate::engine::job_time_limit().saturating_add(Duration::from_secs(60)),
    }
}

/// The engines one server answers for: the project it started with (if any), and every
/// repository a call named with `project_dir`, opened on first use and kept.
struct Projects {
    default: Option<PathBuf>,
    engines: HashMap<PathBuf, Engine>,
    /// Where the server started; named in the refusal when there is no project.
    cwd: PathBuf,
    budget: Duration,
}

impl Projects {
    fn open(
        &mut self,
        key: PathBuf,
        project: &Path,
        storage: Option<&Path>,
        worktree: Option<PathBuf>,
    ) -> Result<(), String> {
        if !self.engines.contains_key(&key) {
            let mut engine = Engine::open(project, storage)?;
            engine.default_worktree = worktree;
            engine.call_budget = Some(self.budget);
            self.engines.insert(key, engine);
        }
        Ok(())
    }

    /// The engine for this call: `project_root` / `project_dir` (nearest git root, refusing
    /// `$HOME` and filesystem roots unless `allow_home_root: true`), or the server's own project.
    fn engine_for(&mut self, args: &Value) -> Result<&mut Engine, String> {
        let allow_home = args
            .get("allow_home_root")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let raw_named = args.get("project_root").or_else(|| args.get("project_dir"));
        let named = match raw_named {
            None => None,
            Some(v) => match v.as_str() {
                Some(s) if !s.trim().is_empty() => Some(s.trim()),
                _ => {
                    return Err(
                        "project_root/project_dir must be a non-empty absolute directory path string"
                            .into(),
                    );
                }
            },
        };
        let key = match named {
            None => self
                .default
                .clone()
                .ok_or_else(|| crate::cli::no_project_message(&self.cwd))?,
            Some(dir) => {
                let path = PathBuf::from(dir);
                if !path.is_absolute() {
                    return Err(format!("project_dir must be an absolute path, got {dir}"));
                }
                let validated = crate::velum::root::validate_root_path(&path, allow_home)
                    .map_err(|e| e.to_string())?;
                if !validated.is_dir() {
                    return Err(format!("project_dir {dir} is not a directory"));
                }
                let root = match crate::velum::root::discover_git_root(&validated, allow_home) {
                    Ok(git_root) => std::fs::canonicalize(&git_root).unwrap_or(git_root),
                    Err(crate::velum::root::RootError::NotGitRepo(_)) => {
                        std::fs::canonicalize(&validated).unwrap_or(validated)
                    }
                    Err(e) => return Err(e.to_string()),
                };
                if !self.engines.contains_key(&root) {
                    // Inside a linked worktree whose main checkout has a snapshot: main's
                    // snapshot answers for this tree, as when the server starts there.
                    let (project, worktree) = match crate::engine::linked_worktree(&root) {
                        Some((main, tree))
                            if main
                                .join(".chisel")
                                .join(crate::store::STORE_NAME)
                                .is_file()
                                && !tree
                                    .join(".chisel")
                                    .join(crate::store::STORE_NAME)
                                    .is_file() =>
                        {
                            (main, Some(tree))
                        }
                        _ => (root.clone(), None),
                    };
                    self.open(root.clone(), &project, None, worktree)?;
                }
                if let Some(eng) = self.engines.get_mut(&root) {
                    eng.allow_home_root = allow_home;
                }
                root
            }
        };
        self.engines
            .get_mut(&key)
            .ok_or_else(|| "project not open".to_string())
    }
}

/// `project`: the project root, or `None` when none was given and `cwd` is in no git repository;
/// then every call must name `project_dir`, and a call without it is refused at once.
pub fn serve(
    project: Option<&Path>,
    cwd: &Path,
    storage: Option<&Path>,
    worktree: Option<&Path>,
) -> Result<(), String> {
    let mut projects = Projects {
        default: None,
        engines: HashMap::new(),
        cwd: cwd.to_path_buf(),
        budget: call_budget(),
    };
    if let Some(project) = project {
        let key = std::fs::canonicalize(project).unwrap_or_else(|_| project.to_path_buf());
        projects.open(
            key.clone(),
            project,
            storage,
            worktree.map(|p| p.to_path_buf()),
        )?;
        projects.default = Some(key);
    }
    // A typo in CHISEL_TOOLS / CHISEL_DISABLE stops the server, so the client shows it as failed.
    // Problems in the project's AGENTS.md block are warnings instead (see `tool_groups`).
    let surface_dir = projects
        .default
        .as_ref()
        .and_then(|k| projects.engines.get(k))
        .map(|e| e.project_dir.clone())
        .unwrap_or_else(|| cwd.to_path_buf());
    let mut surface = Surface::start(&surface_dir).unwrap_or_else(|line| {
        eprintln!("{line}");
        std::process::exit(2);
    });
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let stdout = io::stdout();
    let mut output = stdout.lock();
    loop {
        let (body, newline) = match read_incoming(&mut input) {
            Ok(Some(body)) => body,
            Ok(None) => break,
            Err(FrameError::Oversized {
                id,
                newline,
                message,
                fatal,
            }) => {
                let err_body = Value::object(vec![
                    ("jsonrpc".into(), Value::String("2.0".into())),
                    ("id".into(), id),
                    (
                        "error".into(),
                        Value::object(vec![
                            ("code".into(), Value::Int(-32600)),
                            ("message".into(), Value::String(message.clone())),
                        ]),
                    ),
                ]);
                write_message(
                    &mut output,
                    &json::to_string(&err_body).unwrap_or_default(),
                    newline,
                )
                .map_err(|e| e.to_string())?;
                if fatal {
                    return Err(message);
                }
                continue;
            }
            Err(FrameError::Parse { newline, message }) => {
                let err_body = Value::object(vec![
                    ("jsonrpc".into(), Value::String("2.0".into())),
                    ("id".into(), Value::Null),
                    (
                        "error".into(),
                        Value::object(vec![
                            ("code".into(), Value::Int(-32700)),
                            ("message".into(), Value::String(message)),
                        ]),
                    ),
                ]);
                write_message(
                    &mut output,
                    &json::to_string(&err_body).unwrap_or_default(),
                    newline,
                )
                .map_err(|e| e.to_string())?;
                continue;
            }
            Err(FrameError::Fatal {
                newline, message, ..
            }) => {
                let err_body = Value::object(vec![
                    ("jsonrpc".into(), Value::String("2.0".into())),
                    ("id".into(), Value::Null),
                    (
                        "error".into(),
                        Value::object(vec![
                            ("code".into(), Value::Int(-32700)),
                            ("message".into(), Value::String(message.clone())),
                        ]),
                    ),
                ]);
                write_message(
                    &mut output,
                    &json::to_string(&err_body).unwrap_or_default(),
                    newline,
                )
                .map_err(|e| e.to_string())?;
                return Err(message);
            }
        };
        let Ok(msg) = json::parse(&body) else {
            let err = Value::object(vec![
                ("jsonrpc".into(), Value::String("2.0".into())),
                ("id".into(), Value::Null),
                (
                    "error".into(),
                    Value::object(vec![
                        ("code".into(), Value::Int(-32700)),
                        ("message".into(), Value::String("parse error".into())),
                    ]),
                ),
            ]);
            write_message(
                &mut output,
                &json::to_string(&err).unwrap_or_default(),
                newline,
            )
            .map_err(|e| e.to_string())?;
            continue;
        };
        if !matches!(msg, Value::Object(_)) {
            let err = Value::object(vec![
                ("jsonrpc".into(), Value::String("2.0".into())),
                ("id".into(), Value::Null),
                (
                    "error".into(),
                    Value::object(vec![
                        ("code".into(), Value::Int(-32600)),
                        (
                            "message".into(),
                            Value::String("request must be a JSON object".into()),
                        ),
                    ]),
                ),
            ]);
            write_message(
                &mut output,
                &json::to_string(&err).unwrap_or_default(),
                newline,
            )
            .map_err(|e| e.to_string())?;
            continue;
        }
        let method = msg.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let id = msg.get("id").cloned();
        if let Some(ref id_val) = id {
            let valid_id = match id_val {
                Value::Null | Value::Int(_) | Value::String(_) | Value::Shared(_) => true,
                Value::Float(f) => f.is_finite(),
                _ => false,
            };
            if !valid_id {
                let err = Value::object(vec![
                    ("jsonrpc".into(), Value::String("2.0".into())),
                    ("id".into(), Value::Null),
                    (
                        "error".into(),
                        Value::object(vec![
                            ("code".into(), Value::Int(-32600)),
                            (
                                "message".into(),
                                Value::String(
                                    "Invalid Request: id must be string, number, or null".into(),
                                ),
                            ),
                        ]),
                    ),
                ]);
                write_message(
                    &mut output,
                    &json::to_string(&err).unwrap_or_default(),
                    newline,
                )
                .map_err(|e| e.to_string())?;
                continue;
            }
        }
        if (method.starts_with("notifications/")
            || method == "initialized"
            || id.is_none() && method != "initialize")
            && (method == "initialized" || method.starts_with("notifications/"))
        {
            continue;
        }
        // An agent may edit the agent-tools block mid-session. Tell the client before answering.
        if id.is_some() && surface.refresh() {
            let note = Value::object(vec![
                ("jsonrpc".into(), Value::String("2.0".into())),
                (
                    "method".into(),
                    Value::String("notifications/tools/list_changed".into()),
                ),
            ]);
            write_message(
                &mut output,
                &json::to_string(&note).unwrap_or_default(),
                newline,
            )
            .map_err(|e| e.to_string())?;
        }
        let groups: &ToolFilter = &surface.filter;
        let result = match method {
            "initialize" => Value::object(vec![
                ("protocolVersion".into(), Value::String("2024-11-05".into())),
                (
                    "capabilities".into(),
                    Value::object(vec![(
                        "tools".into(),
                        Value::object(vec![("listChanged".into(), Value::Bool(true))]),
                    )]),
                ),
                (
                    "serverInfo".into(),
                    Value::object(vec![
                        ("name".into(), Value::String("chisel".into())),
                        (
                            "version".into(),
                            Value::String(env!("CARGO_PKG_VERSION").into()),
                        ),
                    ]),
                ),
                (
                    "instructions".into(),
                    Value::String({
                        let mut lines = vec![instructions(groups)];
                        if projects.default.is_none() {
                            lines.push(format!(
                                "{} Pass project_dir on every call.",
                                crate::cli::no_project_message(&projects.cwd)
                            ));
                        }
                        lines.extend(surface.report_lines());
                        lines.join("\n")
                    }),
                ),
            ]),
            "tools/list" => groups.filter_list(tool_list_json()),
            "tools/call" => {
                let params = msg.get("params");
                let name = params
                    .and_then(|p| p.get("name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let empty = Value::object(vec![]);
                let args = params.and_then(|p| p.get("arguments")).unwrap_or(&empty);
                let mut engine = None;
                let outcome = match groups.disabled_message(name) {
                    Some(line) => Err(DisabledTool(line)),
                    None => match projects.engine_for(args) {
                        Err(e) => Ok(Err(e)),
                        Ok(found) => {
                            let call = without_project_dir(args);
                            let reply = found.dispatch(name, &call);
                            engine = Some(found);
                            Ok(reply)
                        }
                    },
                };
                match outcome {
                    Err(DisabledTool(line)) => Value::object(vec![
                        (
                            "content".into(),
                            Value::Array(vec![Value::object(vec![
                                ("type".into(), Value::String("text".into())),
                                ("text".into(), Value::String(line)),
                            ])]),
                        ),
                        ("isError".into(), Value::Bool(true)),
                    ]),
                    Ok(Ok(mut result)) => {
                        if name == "stats" && surface.configured() {
                            result.insert("tool_groups", Value::String(groups.summary()));
                            if !surface.file.warnings.is_empty() {
                                result.insert(
                                    "tool_groups_warnings",
                                    Value::Array(
                                        surface
                                            .file
                                            .warnings
                                            .iter()
                                            .cloned()
                                            .map(Value::String)
                                            .collect(),
                                    ),
                                );
                            }
                        }
                        let mut steps = compute_next_steps(name, &result);
                        if name == "suggest_tests" {
                            let file = args.get("file_path").and_then(|v| v.as_str());
                            if let Some(warning) = engine.as_ref().and_then(|e| {
                                crate::next_steps::eval_warning(
                                    e.project_dir.as_path(),
                                    file,
                                    groups.enabled("risk_map"),
                                )
                            }) {
                                steps.push(warning);
                            }
                        }
                        let steps = visible_steps(steps, groups);
                        name_tools_in(&mut result, &crate::engine::tool_prefix());
                        crate::sanitize::sanitize_mcp_value(&mut result);
                        let failed = is_error_reply(name, &result);
                        let verbose = args
                            .get("verbose")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        let mut full_pairs = vec![("result".into(), result.clone())];
                        if !steps.is_empty() {
                            full_pairs.push(("next_steps".into(), Value::Array(steps.clone())));
                        }
                        let full_payload = Value::object(full_pairs);
                        let pretty = json::to_string_pretty(&full_payload)
                            .unwrap_or_else(|_| "{\"result\":null}".into());
                        let text = if failed || verbose || pretty.len() <= 4096 {
                            pretty
                        } else {
                            let shaped_result = crate::warm::compact_value(result, false, 2800);
                            let mut compact_pairs = vec![("result".into(), shaped_result)];
                            if !steps.is_empty() {
                                compact_pairs.push(("next_steps".into(), Value::Array(steps)));
                            }
                            let compact_payload = Value::object(compact_pairs);
                            let compact_str = json::to_string(&compact_payload)
                                .unwrap_or_else(|_| "{\"result\":null}".into());
                            if compact_str.len() <= 4096 {
                                compact_str
                            } else {
                                let tighter = crate::warm::compact_value(
                                    compact_payload,
                                    false,
                                    crate::warm::COMPACT_MAX_BYTES,
                                );
                                json::to_string(&tighter)
                                    .unwrap_or_else(|_| "{\"result\":null}".into())
                            }
                        };
                        let mut reply = vec![(
                            "content".into(),
                            Value::Array(vec![Value::object(vec![
                                ("type".into(), Value::String("text".into())),
                                ("text".into(), Value::String(text)),
                            ])]),
                        )];
                        if failed {
                            reply.push(("isError".into(), Value::Bool(true)));
                        }
                        Value::object(reply)
                    }
                    Ok(Err(e)) => Value::object(vec![
                        (
                            "content".into(),
                            Value::Array(vec![Value::object(vec![
                                ("type".into(), Value::String("text".into())),
                                (
                                    "text".into(),
                                    Value::String(
                                        json::to_string(&Value::object(vec![
                                            ("status".into(), Value::String("error".into())),
                                            (
                                                "message".into(),
                                                Value::String(
                                                    crate::sanitize::sanitize_untrusted_text(&e),
                                                ),
                                            ),
                                        ]))
                                        .unwrap_or_default(),
                                    ),
                                ),
                            ])]),
                        ),
                        ("isError".into(), Value::Bool(true)),
                    ]),
                }
            }
            "ping" => Value::object(vec![]),
            _ => {
                if let Some(id) = id {
                    let err = Value::object(vec![
                        ("jsonrpc".into(), Value::String("2.0".into())),
                        ("id".into(), id),
                        (
                            "error".into(),
                            Value::object(vec![
                                ("code".into(), Value::Int(-32601)),
                                ("message".into(), Value::String("method not found".into())),
                            ]),
                        ),
                    ]);
                    write_message(
                        &mut output,
                        &json::to_string(&err).unwrap_or_default(),
                        newline,
                    )
                    .map_err(|e| e.to_string())?;
                }
                continue;
            }
        };
        if let Some(id) = id {
            let resp = Value::object(vec![
                ("jsonrpc".into(), Value::String("2.0".into())),
                ("id".into(), id),
                ("result".into(), result),
            ]);
            write_message(
                &mut output,
                &json::to_string(&resp).map_err(|e| e.message)?,
                newline,
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// The `initialize` instructions: what to call when, naming tools as the agent sees them. Behind
/// Mem-Harness (`MEM_HARNESS=1`) the advice for a standalone server is left out.
fn instructions(groups: &ToolFilter) -> String {
    let t = |name: &str| format!("{}{name}", crate::engine::tool_prefix());
    let mut text = format!(
        "Which tests do I need to run for what I just changed? Call {} (in a git worktree pass worktree_root; committed work too: since=main); its run field holds the commands. After the run, {} each result; {} then says which reached tests have no result on this tree. A read tool on a project never analysed analyses it first, and one on a map behind HEAD refreshes it first (map_refreshed; map_age when it is still behind). {} and {} block until done; pass waitSeconds for an early answer with a job_id, and {} waits for that job. Branch on status.",
        t("diff_impact"), t("record_result"), t("diff_impact"), t("analyze"), t("update"), t("job_status")
    );
    if groups.enabled("issues") {
        text.push_str(&format!(
            " A recorded or captured failure becomes an issue: {}.",
            t("issues")
        ));
    }
    if !crate::engine::under_harness() {
        text.push_str(" Storage is .chisel/store (CHISEL_STORAGE_DIR). Every tool takes project_dir (absolute path in a git repo) to answer for another repository. This process is stdio MCP (chisel serve-mcp).");
    }
    text
}

/// `next_steps` without steps that name a switched-off tool, and with tool names as the agent
/// sees them (`MEM_HARNESS_TOOL_PREFIX`).
fn visible_steps(steps: Vec<Value>, groups: &ToolFilter) -> Vec<Value> {
    let prefix = crate::engine::tool_prefix();
    steps
        .into_iter()
        .filter(|step| {
            step.get("tool")
                .and_then(|v| v.as_str())
                .is_none_or(|tool| groups.enabled(tool))
        })
        .map(|mut step| {
            if let Some(tool) = step
                .get("tool")
                .and_then(|v| v.as_str())
                .map(|t| t.to_string())
            {
                step.insert("tool", Value::String(format!("{prefix}{tool}")));
            }
            if let Some(reason) = step
                .get("reason")
                .and_then(|v| v.as_str())
                .map(|r| name_tools(r, &prefix))
            {
                step.insert("reason", Value::String(reason));
            }
            step
        })
        .collect()
}

/// `text` with every tool name that has an underscore (`record_result`, `diff_impact`) written
/// as the agent sees it. One-word names are English words too and are left alone; text that
/// calls one builds the name with the prefix itself.
pub fn name_tools(text: &str, prefix: &str) -> String {
    if prefix.is_empty() {
        return text.to_string();
    }
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::with_capacity(text.len() + 16);
    let mut rest = text;
    'scan: while !rest.is_empty() {
        for tool in crate::schemas::TOOL_NAMES
            .iter()
            .filter(|t| t.contains('_'))
        {
            if let Some(after) = rest.strip_prefix(tool) {
                let before_ok = !out.chars().next_back().is_some_and(word);
                if before_ok && !after.chars().next().is_some_and(word) {
                    out.push_str(prefix);
                    out.push_str(tool);
                    rest = after;
                    continue 'scan;
                }
            }
        }
        let c = rest.chars().next().unwrap_or(' ');
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// The reply's own sentences (`hint`, `summary`, `message`, ...) with tool names as the agent
/// sees them; data (ids, paths, commands) is left as it is.
fn name_tools_in(value: &mut Value, prefix: &str) {
    if prefix.is_empty() {
        return;
    }
    match value {
        Value::Object(pairs) => {
            for (k, v) in pairs.iter_mut() {
                if matches!(
                    k.as_str(),
                    "hint"
                        | "summary"
                        | "message"
                        | "reason"
                        | "run_note"
                        | "analyzed_first"
                        | "error"
                ) {
                    if let Some(text) = v.as_str().map(|t| name_tools(t, prefix)) {
                        *v = Value::String(text);
                        continue;
                    }
                }
                name_tools_in(v, prefix);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|v| name_tools_in(v, prefix)),
        _ => {}
    }
}

/// Replies that are errors are marked `isError`. Structured cold-start `"indexing"` replies
/// are intentionally NON-errors so hosts never log them as backend failures.
fn is_error_reply(name: &str, result: &Value) -> bool {
    match result.get("status").and_then(|v| v.as_str()) {
        Some("indexing") => false,
        Some("error" | "git_error" | "no_data" | "building" | "not_found") => true,
        Some("failed") => name == "job_status",
        _ => false,
    }
}

/// Strip routing arguments (`project_root`, `project_dir`, `allow_home_root`) before forwarding.
fn without_project_dir(args: &Value) -> Value {
    match args.as_object() {
        Some(pairs)
            if pairs.iter().any(|(k, _)| {
                matches!(
                    k.as_str(),
                    "project_dir" | "project_root" | "allow_home_root"
                )
            }) =>
        {
            Value::Object(
                pairs
                    .iter()
                    .filter(|(k, _)| {
                        !matches!(
                            k.as_str(),
                            "project_dir" | "project_root" | "allow_home_root"
                        )
                    })
                    .cloned()
                    .collect(),
            )
        }
        _ => args.clone(),
    }
}
