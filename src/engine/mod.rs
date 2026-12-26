//! Analysis engine. Tool names and result shapes follow `AGENTS.md`.
//! The snapshot is `.chisel/store`. `chisel.db` is never opened.

mod analyze;
mod callers;
mod fresh;
pub(crate) use fresh::{
    age_text, analysed_at_of, behind_fields, file_mtime_iso_utc, now_iso_utc, read_head,
    refresh_estimate,
};
mod issues;
pub use issues::{classify_failure, CaptureSummary, FailureClass, NextRole};
mod history_churn;
mod overlay;
mod polyglot_callers;
mod query;
mod resolve;
mod rust_tests;
mod selection;
pub use overlay::{git_root, linked_worktree};
mod locks;

use crate::extract::{self, CodeUnit, Dep};
use crate::git::{self, GitAnalyzer};
use crate::impact;
use crate::json::Value;
use crate::store::{self, Store};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::thread;

pub(crate) struct LiveJob {
    id: String,
    status: String,
    progress: i64,
    cancel: bool,
    project: PathBuf,
    storage: PathBuf,
    kind: String,
    /// `analyze`'s `directory`, carried into the job's own engine.
    directory: Option<String>,
    /// The finished job's reply (`completed`) or error (`failed`), for `job_status`.
    result: Option<Value>,
    error: Option<String>,
    /// When the job started: a job past `job_time_limit` stops as a cancel would.
    started: std::time::Instant,
}

/// Upper cap on `CHISEL_JOB_TIME_LIMIT_SECS` (7 days) so `Duration` / `Instant` arithmetic
/// can never overflow even if a caller passes `u64::MAX`.
pub(crate) const MAX_JOB_TIME_LIMIT_SECS: u64 = 7 * 86_400;

/// The longest one `analyze` or `update` job may run (`CHISEL_JOB_TIME_LIMIT_SECS`, default six
/// hours, capped at 7 days). Past it the job stops between files and ends `failed`, naming the limit.
pub(crate) fn job_time_limit() -> std::time::Duration {
    let secs = std::env::var("CHISEL_JOB_TIME_LIMIT_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(6 * 3600)
        .min(MAX_JOB_TIME_LIMIT_SECS);
    std::time::Duration::from_secs(secs)
}

/// The job ran past `job_time_limit`.
pub(crate) fn job_over_time(id: &str) -> bool {
    job_lock()
        .lock()
        .ok()
        .and_then(|jobs| {
            jobs.iter()
                .find(|j| j.id == id)
                .map(|j| j.started.elapsed() > job_time_limit())
        })
        .unwrap_or(false)
}

pub(crate) fn job_lock() -> &'static Mutex<Vec<LiveJob>> {
    static JOBS: Mutex<Vec<LiveJob>> = Mutex::new(Vec::new());
    &JOBS
}

/// `MEM_HARNESS_TOOL_PREFIX`: behind Mem-Harness an agent sees tool `x` as this prefix plus `x`
/// (`chisel_` + `diff_impact`). Empty when unset. Every hint that names a tool uses it.
pub(crate) fn tool_prefix() -> String {
    std::env::var("MEM_HARNESS_TOOL_PREFIX").unwrap_or_default()
}

/// `MEM_HARNESS=1`: running behind Mem-Harness, which starts this server in the project root and
/// owns the configuration, so advice for a standalone set-up is left out.
pub(crate) fn under_harness() -> bool {
    std::env::var("MEM_HARNESS").is_ok_and(|v| v.trim() == "1")
}

/// A one-line account of an `analyze` or `update` reply, for a job's `summary`.
pub(crate) fn result_counts(result: &Value) -> String {
    let n = |k: &str| result.get(k).and_then(|v| v.as_i64());
    if let Some(files) = n("code_files_scanned") {
        return format!(
            "{files} code files, {} code units, {} test units, {} test edges, {} commits",
            n("code_units_found").unwrap_or(0),
            n("test_units_found").unwrap_or(0),
            n("test_edges_built").unwrap_or(0),
            n("commits_parsed").unwrap_or(0)
        );
    }
    if let Some(files) = n("files_updated") {
        return format!(
            "{files} files re-indexed, {} new commits",
            n("new_commits").unwrap_or(0)
        );
    }
    "done".to_string()
}

pub(crate) const UNASSIGNED_SHARD: &str = "_unassigned";

pub(crate) fn shard_name_for<'a>(file: &str, shards: &'a [(String, String)]) -> Option<&'a str> {
    let mut best: Option<&str> = None;
    let mut best_len = 0usize;
    for (name, prefix) in shards {
        if (file == prefix.as_str() || file.starts_with(&format!("{prefix}/")))
            && prefix.len() >= best_len
        {
            best = Some(name.as_str());
            best_len = prefix.len();
        }
    }
    best
}

fn env_allows_repo_extractor() -> bool {
    match std::env::var("CHISEL_ALLOW_REPO_EXTRACTOR") {
        Ok(value) => value == "1" || value.eq_ignore_ascii_case("true"),
        Err(_) => false,
    }
}

pub(crate) fn shard_owner<'a>(file: &str, shards: &'a [(String, String)]) -> &'a str {
    shard_name_for(file, shards).unwrap_or(UNASSIGNED_SHARD)
}

pub(crate) fn parse_shard_spec(spec: &str, project: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for part in spec.split(',') {
        let part = part.trim().trim_matches('/');
        if part.is_empty() {
            continue;
        }
        let (name, prefix) = if let Some((name, prefix)) = part.split_once(':') {
            (
                name.trim().trim_matches('/').to_string(),
                prefix.trim().trim_matches('/').to_string(),
            )
        } else {
            (part.to_string(), part.to_string())
        };
        if let Some(base) = prefix.strip_suffix("/*") {
            let base = base.trim_matches('/');
            let Ok(canon_proj_raw) = fs::canonicalize(project) else {
                continue;
            };
            let canon_project = crate::velum::root::strip_verbatim_prefix(&canon_proj_raw);
            let dir = if base.is_empty() {
                canon_project.clone()
            } else {
                if base.contains('\0')
                    || base.contains(':')
                    || Path::new(base)
                        .components()
                        .any(|c| !matches!(c, std::path::Component::Normal(_)))
                {
                    continue;
                }
                let joined = canon_project.join(base);
                if crate::allowlist_sig::reject_reparse_below(&canon_project, &joined, "shard")
                    .is_err()
                {
                    continue;
                }
                let Ok(dmeta) = fs::symlink_metadata(&joined) else {
                    continue;
                };
                if crate::os_trust::is_symlink_or_reparse(&dmeta) || !dmeta.is_dir() {
                    continue;
                }
                let Ok(canon_dir) = fs::canonicalize(&joined) else {
                    continue;
                };
                if !crate::corpus_guard::is_within_root(
                    &crate::velum::root::strip_verbatim_prefix(&canon_dir),
                    &canon_project,
                ) {
                    continue;
                }
                joined
            };
            let mut kids = Vec::new();
            if let Ok(rd) = fs::read_dir(&dir) {
                for ent in rd.flatten() {
                    let path = ent.path();
                    let Ok(meta) = fs::symlink_metadata(&path) else {
                        continue;
                    };
                    if crate::os_trust::is_symlink_or_reparse(&meta) || !meta.is_dir() {
                        continue;
                    }
                    let Ok(canon_ent) = fs::canonicalize(&path) else {
                        continue;
                    };
                    if !crate::corpus_guard::is_within_root(
                        &crate::velum::root::strip_verbatim_prefix(&canon_ent),
                        &canon_project,
                    ) {
                        continue;
                    }
                    let child = ent.file_name().to_string_lossy().to_string();
                    if child.starts_with('.') {
                        continue;
                    }
                    let rel = if base.is_empty() {
                        child
                    } else {
                        format!("{base}/{child}")
                    };
                    kids.push(rel);
                }
            }
            kids.sort();
            for rel in kids {
                out.push((rel.clone(), rel));
            }
            let _ = name;
        } else if !prefix.is_empty() {
            out.push((name, prefix));
        }
    }
    out
}

pub(crate) fn shards_from_toml(text: &str) -> Option<String> {
    let start = text.find('[')?;
    let end = text[start + 1..].find(']')? + start + 1;
    if !text[..start].contains("shards") {
        return None;
    }
    let mut parts = Vec::new();
    for raw in text[start + 1..end].split(',') {
        let part = raw
            .trim()
            .trim_matches(|c| c == '"' || c == '\'' || c == ' ');
        if !part.is_empty() {
            parts.push(part.to_string());
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(","))
    }
}

pub(crate) fn load_shard_config(project: &Path) -> Vec<(String, String)> {
    if let Ok(spec) = std::env::var("CHISEL_SHARDS") {
        if !spec.trim().is_empty() {
            return parse_shard_spec(&spec, project);
        }
    }
    let path = project.join(".chisel").join("shards.toml");
    if let Ok(text) = fs::read_to_string(path) {
        if let Some(spec) = shards_from_toml(&text) {
            return parse_shard_spec(&spec, project);
        }
    }
    Vec::new()
}

pub(crate) fn job_cancel_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("job-cancel-{id}"))
}

pub(crate) fn job_should_stop(id: &str, dir: &Path) -> bool {
    if job_cancel_path(dir, id).exists() {
        return true;
    }
    job_lock()
        .lock()
        .ok()
        .and_then(|jobs| {
            jobs.iter().find(|j| j.id == id).map(|j| {
                j.cancel || j.status == "cancelled" || j.started.elapsed() > job_time_limit()
            })
        })
        .unwrap_or(false)
}

pub(crate) fn set_job_outcome(id: &str, result: Option<Value>, error: Option<String>) {
    if let Ok(mut jobs) = job_lock().lock() {
        if let Some(job) = jobs.iter_mut().find(|j| j.id == id) {
            job.result = result;
            job.error = error;
        }
    }
}

pub(crate) fn set_job(id: &str, status: &str, progress: i64) {
    if let Ok(mut jobs) = job_lock().lock() {
        if let Some(job) = jobs.iter_mut().find(|j| j.id == id) {
            job.status = status.to_string();
            job.progress = progress;
        }
    }
}

const NO_DATA_MSG: &str = "No analysis data: the snapshot holds no code units. Call analyze; if it already ran, it found no code file Chisel reads in this project.";

/// Read tools that need the snapshot. On a project never analysed, the first call analyses it
/// (MCP: as a job, waited for up to `first_use_wait`) and then answers.
pub(crate) const FIRST_USE_TOOLS: [&str; 14] = [
    "diff_impact",
    "suggest_tests",
    "impact",
    "test_gaps",
    "risk_map",
    "stale_tests",
    "triage",
    "stats",
    "churn",
    "ownership",
    "coupling",
    "history",
    "who_reviews",
    "trace",
];

pub(crate) fn missing_arg(tool: &str, field: &str) -> Value {
    let mut value = Value::object(vec![
        ("status".into(), Value::String("error".into())),
        (
            "message".into(),
            Value::String(format!("{tool} requires {field}")),
        ),
    ]);
    if tool == "suggest_tests" && field == "file_path" {
        value.insert(
            "hint",
            Value::String("Pass the source file to rank tests for.".into()),
        );
    }
    value
}

pub(crate) fn argument_missing(args: &Value, field: &str, ty: &str) -> bool {
    let Some(value) = args.get(field) else {
        return true;
    };
    match value {
        Value::Null => true,
        Value::String(text) if text.is_empty() => true,
        Value::Shared(text) if text.as_str().is_empty() => true,
        Value::Array(items) if items.is_empty() => true,
        _ if ty == "boolean" => !matches!(value, Value::Bool(_)),
        _ => false,
    }
}

pub(crate) fn first_missing_required(name: &str, args: &Value) -> Option<String> {
    for field in crate::schemas::required_fields(name) {
        let ty = crate::schemas::field_type(name, &field).unwrap_or_default();
        if argument_missing(args, &field, &ty) {
            return Some(field);
        }
    }
    None
}

pub(crate) enum AutoPlan {
    Off,
    Run,
    Skip(&'static str),
    /// More files changed than the inline limit: an `update` job was started (or one was
    /// already running) and the read answers from the snapshot as it is.
    Queued {
        reason: &'static str,
        job_id: String,
        changed: usize,
        limit: usize,
    },
}

/// `diff_impact` rows listed unless `limit` says otherwise; the rest is summarised in groups.
pub(crate) const DEFAULT_DIFF_LIMIT: i64 = 50;

/// `auto_update` refreshes inline at or under this many changed files unless told otherwise.
pub(crate) const DEFAULT_AUTO_UPDATE_LIMIT: usize = 50;

pub struct Engine {
    pub project_dir: PathBuf,
    pub store: Store,
    git: GitAnalyzer,
    /// When set, `working_tree` reads are allowed. Default false.
    pub include_ignored: bool,
    pub working_tree: bool,
    /// When true, `.chisel/extensions.toml` may name a program to execute.
    pub allow_repo_extractor: bool,
    pub shards: Vec<(String, String)>,
    only_files: Option<BTreeSet<String>>,
    active_job: Option<String>,
    diff_ref_override: Option<String>,
    /// `diff_impact`: for a changed Rust function `(file, name)`, the owner types of the changed
    /// definitions (`""` free). Edges resolved through another owner of that name are not hits.
    changed_owners: HashMap<(String, String), BTreeSet<String>>,
    /// `impacted`: (test id, changed unit it reaches, weight) for every hit, so `diff_impact`
    /// can rank by how many changed units a test reaches and how rare each one is.
    reach_log: Vec<(String, String, f64)>,
    /// `diff_impact`: tests an always-run rule or a read path names, one row per test; the reply
    /// lists them collapsed per test file in `guards`.
    guard_rows: Vec<Value>,
    /// How many paths the diff changed: a guard entry names the file that brought it in only
    /// when there is more than one.
    diff_paths: usize,
    /// `diff_impact`: every changed or untracked non-`.chisel/` path in the diff.
    diff_every_path: Vec<String>,
    /// `diff_impact`: per-file `-U0` unified diff sections already fetched from git.
    diff_sections: BTreeMap<String, String>,
    /// `diff_impact`: untracked non-`.chisel/` files in the working tree.
    diff_untracked: Vec<String>,
    /// `diff_impact`: changed code unit names per file.
    diff_changed_units: BTreeMap<String, Vec<String>>,
    /// `diff_impact`: the resolved ref/commit the diff was computed against.
    diff_base_ref: Option<String>,
    /// `diff_impact`: include verbose audit fields (`verification_contract`, `tool_ledger`).
    diff_verbose: bool,
    /// `diff_impact`: optional Limes TCB `added_in_diff` signal (Idea 2.2 R2 hook).
    diff_tcb_added: u64,
    /// `diff_impact`: optional Limes receipt label for elevation reason.
    diff_limes_source: Option<String>,
    /// `diff_impact`: Law G4 working-tree denominator accounting for the latest diff.
    diff_denominator: Option<crate::velum::git_union::DenominatorAccounting>,
    /// Allow `$HOME` / filesystem root when explicitly authorized (`allow_home_root: true`).
    pub allow_home_root: bool,
    /// `diff_impact`: the reply's row cap (`limit`); past it rows are summarised in groups.
    diff_limit: usize,
    /// `auto_update`: refresh inline at or under this many changed files (`auto_update_limit`,
    /// `CHISEL_AUTO_UPDATE_LIMIT`).
    auto_update_limit: usize,
    /// `diff_impact` `since`: diff from the merge-base of this ref and HEAD.
    diff_since: Option<String>,
    /// Metadata a tool adds to its reply (`since`, `base`, `worktree`); a list reply becomes
    /// `{"items": [...], ...}` when there is any.
    reply_meta: Vec<(crate::json::SharedStr, Value)>,
    /// `update` also records new mtimes of files whose content did not change (overlays: a
    /// worktree's files all have their own mtimes).
    restamp_unchanged: bool,
    /// For an overlay: the main checkout, whose files tell a line-ending-only difference apart.
    overlay_base: Option<PathBuf>,
    /// For an overlay's first refresh: files git reports as identical to main's indexed content,
    /// stamped by stat instead of read (a fresh checkout's first read is slow).
    known_same: std::collections::HashSet<String>,
    /// Where a file's content is read from (an overlay reads unchanged files from main).
    source_base: Option<Sources>,
    /// Overlay engines by canonical worktree path (`worktree_root`), kept while this one lives.
    overlays: HashMap<PathBuf, Box<Engine>>,
    /// The worktree read/query tools answer for when `worktree_root` is not passed (the process
    /// was started inside a linked worktree of this project).
    pub default_worktree: Option<PathBuf>,
    /// CLI: no client timeout, so `analyze` with `force` runs inline instead of as a job.
    pub inline_jobs: bool,
    /// MCP: the longest a call may take. `analyze` and `update` run as a job and answer
    /// `auto_queued` with its `job_id` when it is still running then; `job_status` waits as long
    /// for the job to finish. `None` (CLI, HTTP, library): calls run to completion.
    pub call_budget: Option<std::time::Duration>,
    /// Set when this call found no snapshot and analysed the project first: the line the reply
    /// carries in `analyzed_first`.
    first_analyzed: Option<String>,
    /// `record_result` with `worktree_root`: the checkout the tests ran in, whose HEAD and tree
    /// the result names. `None`: the project itself.
    result_root: Option<PathBuf>,
    /// `impact`/`diff_impact` depth: 1 is direct edges only; 2 and 3 add tests of the changed
    /// functions' callers, and their callers.
    pub impact_depth: usize,
    directory: Option<String>,
    pub source_reads: u64,
    pub bare_index_builds: u64,
    coverage_mode: String,
    proximity_adjustment: bool,
    exclude_new_file_boost: bool,
    /// Drop test files from risk, gaps, and triage unless the caller opts out.
    pub exclude_tests: bool,
    /// `suggest_tests` fallback_to_all. Stem fallback still runs when this is false and nothing matched.
    pub fallback_to_all: bool,
    /// `test_gaps` file scope. Directory scope uses `directory`.
    scope_file: Option<String>,
    /// Parent storage dir when this engine is a shard view. Result rows live there.
    result_log: Option<PathBuf>,
    /// `(shard name, full shard config)` for overlaying cross edges. `shards` stays empty on a view.
    shard_view: Option<(String, Vec<(String, String)>)>,
    overlay_applied: bool,
    /// Per-function churn and blame from batched `git log -p` streams (`crate::history`).
    /// Off: one `git log -L` per function and one `git blame` per file.
    pub history_stream: bool,
}

impl Engine {
    pub fn open(project_dir: &Path, storage_dir: Option<&Path>) -> Result<Self, String> {
        let project_dir =
            fs::canonicalize(project_dir).unwrap_or_else(|_| project_dir.to_path_buf());
        let storage = match storage_dir {
            Some(p) => p.to_path_buf(),
            None => project_dir.join(".chisel"),
        };
        let store = Store::open(&storage)?;
        let git = GitAnalyzer::new(project_dir.to_string_lossy().to_string());
        let include_ignored = std::env::var("CHISEL_INCLUDE_IGNORED").ok().as_deref() == Some("1");
        let mut engine = Engine {
            project_dir,
            store,
            git,
            include_ignored,
            working_tree: false,
            allow_repo_extractor: env_allows_repo_extractor(),
            shards: Vec::new(),
            only_files: None,
            active_job: None,
            diff_ref_override: None,
            changed_owners: HashMap::new(),
            reach_log: Vec::new(),
            guard_rows: Vec::new(),
            diff_paths: 0,
            diff_every_path: Vec::new(),
            diff_sections: BTreeMap::new(),
            diff_untracked: Vec::new(),
            diff_changed_units: BTreeMap::new(),
            diff_base_ref: None,
            diff_verbose: false,
            diff_tcb_added: 0,
            diff_limes_source: None,
            diff_denominator: None,
            allow_home_root: false,
            diff_limit: DEFAULT_DIFF_LIMIT as usize,
            auto_update_limit: DEFAULT_AUTO_UPDATE_LIMIT,
            diff_since: None,
            reply_meta: Vec::new(),
            restamp_unchanged: false,
            overlay_base: None,
            known_same: std::collections::HashSet::new(),
            source_base: None,
            overlays: HashMap::new(),
            default_worktree: None,
            inline_jobs: false,
            call_budget: None,
            first_analyzed: None,
            result_root: None,
            impact_depth: DEFAULT_IMPACT_DEPTH,
            directory: None,
            source_reads: 0,
            bare_index_builds: 0,
            coverage_mode: "line".into(),
            proximity_adjustment: true,
            exclude_new_file_boost: false,
            exclude_tests: true,
            fallback_to_all: false,
            scope_file: None,
            result_log: None,
            shard_view: None,
            overlay_applied: false,
            history_stream: true,
        };
        engine.shards = load_shard_config(&engine.project_dir);
        Ok(engine)
    }

    pub fn set_shards(&mut self, shards: Vec<(String, String)>) {
        self.shards = shards;
    }

    pub fn set_git_runner(&mut self, runner: git::GitRunner) {
        self.git.set_runner(runner);
    }

    /// `tool` as the agent sees it (with `MEM_HARNESS_TOOL_PREFIX`).
    pub(crate) fn tool_name(&self, tool: &str) -> String {
        format!("{}{tool}", tool_prefix())
    }

    /// Evaluate and persist an optional monotonic warning burn-down ceiling.
    /// Initializes if absent, ratchets strictly downward when observed < ceiling, holds when
    /// equal, and fails closed without raising the ceiling when observed > ceiling.
    pub fn check_warning_ceiling(
        &mut self,
        scope: &str,
        observed: u64,
    ) -> Result<crate::gate_checks::WarningCeilingOutcome, String> {
        let scope = if scope.trim().is_empty() {
            "default"
        } else {
            scope.trim()
        };
        let _ = self.store.reload();
        let store_prev = self
            .store
            .doc
            .get("warning_ceilings")
            .and_then(|v| v.get(scope))
            .and_then(|v| v.as_i64())
            .filter(|n| *n >= 0)
            .map(|n| n as u64);
        let cfg_path = self.store.dir().join("warning_ceiling.json");
        let file_prev = fs::read_to_string(&cfg_path)
            .ok()
            .and_then(|t| crate::json::parse(&t).ok())
            .and_then(|v| v.get(scope).and_then(|n| n.as_i64()))
            .filter(|n| *n >= 0)
            .map(|n| n as u64);
        // Honor the strictest (lowest) recorded ceiling if both store and sidecar exist.
        let prev = match (store_prev, file_prev) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let outcome = crate::gate_checks::evaluate_warning_ceiling(scope, prev, observed);
        if outcome.passed {
            let mut map = self
                .store
                .doc
                .get("warning_ceilings")
                .and_then(|v| v.as_object())
                .map(|o| o.to_vec())
                .unwrap_or_default();
            match map.iter_mut().find(|(k, _)| k == scope) {
                Some(slot) => slot.1 = Value::Int(outcome.new_ceiling as i64),
                None => map.push((scope.into(), Value::Int(outcome.new_ceiling as i64))),
            }
            self.store
                .doc
                .insert("warning_ceilings", Value::Object(map.clone()));
            self.store.save()?;
            if cfg_path.exists() {
                if let Ok(text) = crate::json::to_string_pretty(&Value::Object(map)) {
                    let _ = fs::write(&cfg_path, text);
                }
            }
        }
        Ok(outcome)
    }
}

/// Where to read a project file. An overlay names main's checkout and the files there that hold
/// the same content as the worktree's; every other file is read from the project itself.
#[derive(Clone)]
pub(crate) struct Sources {
    root: PathBuf,
    base: Option<(PathBuf, std::sync::Arc<std::collections::HashSet<String>>)>,
}

impl Sources {
    pub(crate) fn new(
        root: &Path,
        base: Option<(PathBuf, std::sync::Arc<std::collections::HashSet<String>>)>,
    ) -> Self {
        Sources {
            root: root.to_path_buf(),
            base,
        }
    }

    pub(crate) fn path(&self, rel: &str) -> PathBuf {
        match &self.base {
            Some((dir, same)) if same.contains(rel) => dir.join(rel),
            _ => self.root.join(rel),
        }
    }

    /// The same, but `changed` (this refresh's changed files) are read from the project.
    pub(crate) fn without(&self, changed: &[String]) -> Self {
        let base = self.base.as_ref().map(|(dir, same)| {
            let mut set = (**same).clone();
            for c in changed {
                set.remove(c);
            }
            (dir.clone(), std::sync::Arc::new(set))
        });
        Sources {
            root: self.root.clone(),
            base,
        }
    }
}

impl Engine {
    /// Where to read `rel`'s content.
    pub(crate) fn sources(&self) -> Sources {
        self.source_base
            .clone()
            .unwrap_or_else(|| Sources::new(&self.project_dir, None))
    }
}

/// Filename patterns `looks_like_test` accepts. Rust `#[test]` functions are separate: they are units, not names.
pub(crate) fn test_file_patterns() -> &'static str {
    "test_*.py, *_test.py, *_test.go, *_test.rs, tests/*.rs, *_test.dart, *_spec.rb, test_*.rb, *.test.js, *.test.jsx, *.test.ts, *.test.tsx, *.spec.js, *.spec.jsx, *.spec.ts, *.spec.tsx, *Test.cs, *Tests.cs, *Test.java, Test*.java, *Test.kt, *Test.swift, *Tests.swift, *Test.php"
}

/// The analyze summary's hint: only when no test file matched, which is worth saying.
pub(crate) fn analyze_hint(test_files: i64) -> Option<String> {
    (test_files == 0).then(|| {
        format!(
            "No test files matched {}. Rust #[test] functions are still recorded when a file is not named like a test.",
            test_file_patterns()
        )
    })
}

pub(crate) fn stale_status() -> Value {
    Value::object(vec![
        ("status".into(), Value::String("error".into())),
        ("message".into(), Value::String("stale generation: another chisel process wrote the snapshot during this call. Run the command again.".into())),
    ])
}

pub(crate) fn push_extractor_warnings(summary: &mut Vec<(crate::json::SharedStr, Value)>) {
    let warnings = extract::take_extractor_warnings();
    if warnings.is_empty() {
        return;
    }
    summary.push((
        "extractor_warnings".into(),
        Value::Array(warnings.into_iter().map(Value::String).collect()),
    ));
}

/// The Adsertio evidence pointer for a recorded test result. The path stays the logical
/// `.chisel/store` wherever `CHISEL_STORAGE_DIR` puts the snapshot (Adsertio reads that
/// variable); an `adsertio_claim` accepts it as it is.
pub(crate) fn evidence_pointer(test_id: &str) -> String {
    format!("chisel:.chisel/store#test:{test_id}")
}

pub(crate) fn normalize_test_id(id: &str) -> String {
    let id = id.trim();
    let Some((path, rest)) = id.split_once("::") else {
        return id.to_string();
    };
    if path.contains('/') || path.contains('.') {
        return format!("{path}:{}", rest.replace("::", "."));
    }
    id.replace("::", ":")
}

pub(crate) fn prune_old_results(doc: &mut Value, now: f64) {
    let cutoff = now - 90.0 * 86400.0;
    if doc.get("test_results").and_then(|v| v.as_array()).is_none() {
        doc.insert("test_results", Value::Array(Vec::new()));
    }
    if let Some(results) = doc.get_mut("test_results").and_then(|v| v.as_array_mut()) {
        results.retain(
            |row| match row.get("recorded_at").and_then(|v| v.as_f64()) {
                Some(when) => when >= cutoff,
                None => true,
            },
        );
    }
}

pub(crate) fn append_test_result(doc: &mut Value, test_id: &str, passed: bool, now: f64) {
    append_test_result_full(
        doc,
        test_id,
        passed,
        now,
        None,
        None,
        Some(std::env::consts::OS),
    );
}

/// Longest failure message kept with a result (a test's own words when its run is gone).
pub(crate) const RESULT_MESSAGE_CHARS: usize = 300;

/// One `test_results` row. `message` is kept for a failure only, cut to
/// `RESULT_MESSAGE_CHARS`; `platform` is the OS it ran on (`windows`, `linux`, `macos`).
pub(crate) fn append_test_result_full(
    doc: &mut Value,
    test_id: &str,
    passed: bool,
    now: f64,
    duration_ms: Option<f64>,
    message: Option<&str>,
    platform: Option<&str>,
) {
    if doc.get("test_results").and_then(|v| v.as_array()).is_none() {
        doc.insert("test_results", Value::Array(Vec::new()));
    }
    if let Some(results) = doc.get_mut("test_results").and_then(|v| v.as_array_mut()) {
        let mut row = vec![
            ("test_id".into(), Value::String(normalize_test_id(test_id))),
            ("passed".into(), Value::Bool(passed)),
            ("recorded_at".into(), Value::Float(now)),
        ];
        if let Some(ms) = duration_ms {
            row.push(("duration_ms".into(), Value::Float(ms)));
        }
        if let Some(m) = message.map(str::trim).filter(|m| !m.is_empty() && !passed) {
            let cut: String = m.chars().take(RESULT_MESSAGE_CHARS).collect();
            row.push(("message".into(), Value::String(cut)));
        }
        if let Some(p) = platform.filter(|p| !p.is_empty()) {
            row.push(("platform".into(), Value::String(p.to_string())));
        }
        results.push(Value::object(row));
    }
}

/// How many passes in a row a test had most recently (0 when it never passed or last
/// failed). Read before recording a failure: `N > 0` is "first failure after N passes".
pub(crate) fn passes_in_a_row(doc: &Value, test_id: &str) -> usize {
    let id = normalize_test_id(test_id);
    let Some(results) = doc.get("test_results").and_then(|v| v.as_array()) else {
        return 0;
    };
    let mut n = 0;
    for row in results
        .iter()
        .rev()
        .filter(|r| r.get("test_id").and_then(|v| v.as_str()) == Some(id.as_str()))
    {
        if row.get("passed").and_then(|v| v.as_bool()) == Some(true) {
            n += 1;
        } else {
            break;
        }
    }
    n
}

/// One `test_passes` entry: the commit (HEAD when the tests ran), the time, and, when git could
/// tell, `tree` (the working tree the tests ran against, uncommitted work included) and `dirty`
/// (that tree is not HEAD's).
pub(crate) fn pass_entry(commit: &str, now: f64, tree: Option<&git::WorkTree>) -> Value {
    let mut row = vec![
        ("commit".into(), Value::String(commit.to_string())),
        ("at".into(), Value::Float(now)),
    ];
    if let Some(t) = tree {
        row.push(("tree".into(), Value::String(t.tree.clone())));
        row.push(("dirty".into(), Value::Bool(t.dirty)));
    }
    Value::object(row)
}

/// Records a pass in `test_passes` (test id -> commit, tree and time of its last pass).
pub(crate) fn note_pass(
    doc: &mut Value,
    test_id: &str,
    commit: &str,
    now: f64,
    tree: Option<&git::WorkTree>,
) {
    let mut pass_map: Vec<(crate::json::SharedStr, Value)> = doc
        .get("test_passes")
        .and_then(|v| v.as_object())
        .map(|o| o.to_vec())
        .unwrap_or_default();
    let entry = pass_entry(commit, now, tree);
    match pass_map.iter_mut().find(|(k, _)| k == test_id) {
        Some(slot) => slot.1 = entry,
        None => pass_map.push((test_id.into(), entry)),
    }
    doc.insert("test_passes", Value::Object(pass_map));
}

pub(crate) fn path_in_directory(path: &str, dir: &str) -> bool {
    let dir = dir.trim_matches('/').replace('\\', "/");
    if dir.is_empty() || dir == "." {
        return true;
    }
    let path = path.replace('\\', "/");
    path == dir || path.starts_with(&format!("{dir}/"))
}

/// Newest week fail-rate minus the oldest week fail-rate over 28 days.
/// `None` unless the current week and at least one older week both have a row.
pub(crate) fn flakiness_trend(results: &[Value], test_id: &str, now: f64) -> Option<f64> {
    const WEEK: f64 = 7.0 * 86400.0;
    const WINDOW: f64 = 28.0 * 86400.0;
    let mut total = [0i64; 4];
    let mut failed = [0i64; 4];
    for row in results {
        if row.get("test_id").and_then(|v| v.as_str()) != Some(test_id) {
            continue;
        }
        let Some(when) = row.get("recorded_at").and_then(|v| v.as_f64()) else {
            continue;
        };
        let age = now - when;
        if !(0.0..WINDOW).contains(&age) {
            continue;
        }
        let bucket = (age / WEEK) as usize;
        if bucket >= 4 {
            continue;
        }
        total[bucket] += 1;
        if row.get("passed").and_then(|v| v.as_bool()) == Some(false) {
            failed[bucket] += 1;
        }
    }
    if total[0] == 0 {
        return None;
    }
    let oldest = (1..4).rev().find(|i| total[*i] > 0)?;
    let newest_rate = failed[0] as f64 / total[0] as f64;
    let oldest_rate = failed[oldest] as f64 / total[oldest] as f64;
    Some(crate::json::py_round(
        (newest_rate - oldest_rate).clamp(-1.0, 1.0),
        4,
    ))
}

pub(crate) fn mean_flakiness(ids: &BTreeSet<String>, results: &[Value], now: f64) -> Option<f64> {
    let vals: Vec<f64> = ids
        .iter()
        .filter_map(|id| flakiness_trend(results, id, now))
        .collect();
    if vals.is_empty() {
        return None;
    }
    Some(crate::json::py_round(
        vals.iter().sum::<f64>() / vals.len() as f64,
        4,
    ))
}

pub(crate) fn apply_failure(relevance: f64, rate: f64) -> (f64, f64, f64) {
    if rate == 0.0 {
        return (relevance, 0.0, 1.0);
    }
    let boost = 1.0 + 0.5 * rate;
    (
        relevance * boost,
        crate::json::py_round(rate, 4),
        crate::json::py_round(boost, 4),
    )
}

pub(crate) fn failure_rate_map(results: &[Value]) -> BTreeMap<String, f64> {
    let mut totals: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    for row in results {
        let Some(id) = row.get("test_id").and_then(|v| v.as_str()) else {
            continue;
        };
        if id.is_empty() {
            continue;
        }
        let slot = totals.entry(id.to_string()).or_insert((0, 0));
        slot.0 += 1;
        if row.get("passed").and_then(|v| v.as_bool()) == Some(false) {
            slot.1 += 1;
        }
    }
    totals
        .into_iter()
        .filter(|(_, (total, _))| *total > 0)
        .map(|(id, (total, failed))| (id, failed as f64 / total as f64))
        .collect()
}

pub(crate) fn duration_cv_map(results: &[Value]) -> BTreeMap<String, f64> {
    let mut samples: BTreeMap<String, Vec<(f64, f64)>> = BTreeMap::new();
    for row in results {
        let Some(id) = row.get("test_id").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(duration) = row.get("duration_ms").and_then(|v| v.as_f64()) else {
            continue;
        };
        let when = row
            .get("recorded_at")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        samples
            .entry(id.to_string())
            .or_default()
            .push((when, duration));
    }
    let mut out = BTreeMap::new();
    for (id, mut pairs) in samples {
        pairs.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        let durs: Vec<f64> = pairs.into_iter().take(20).map(|(_, d)| d).collect();
        if durs.len() < 3 {
            continue;
        }
        let mean = durs.iter().sum::<f64>() / durs.len() as f64;
        if mean <= 0.0 {
            continue;
        }
        let var = durs.iter().map(|d| (d - mean) * (d - mean)).sum::<f64>() / durs.len() as f64;
        out.insert(id, (var.sqrt() / mean).min(1.0));
    }
    out
}

pub(crate) fn test_instability(
    ids: &BTreeSet<String>,
    rates: &BTreeMap<String, f64>,
    cvs: &BTreeMap<String, f64>,
) -> f64 {
    if ids.is_empty() {
        return 0.0;
    }
    let rate_vals: Vec<f64> = ids.iter().filter_map(|id| rates.get(id).copied()).collect();
    let cv_vals: Vec<f64> = ids.iter().filter_map(|id| cvs.get(id).copied()).collect();
    let fail_component = if rate_vals.is_empty() {
        0.0
    } else {
        rate_vals.iter().sum::<f64>() / rate_vals.len() as f64
    };
    let cv_component = if cv_vals.is_empty() {
        0.0
    } else {
        cv_vals.iter().sum::<f64>() / cv_vals.len() as f64
    };
    if rate_vals.is_empty() && cv_vals.is_empty() {
        0.0
    } else if rate_vals.is_empty() {
        cv_component.min(1.0)
    } else if cv_vals.is_empty() {
        fail_component
    } else {
        (0.65 * fail_component + 0.35 * cv_component).min(1.0)
    }
}

pub(crate) fn now_secs() -> f64 {
    impact::now_unix()
}

pub(crate) struct ChurnCounts {
    pub commits: i64,
    pub authors: i64,
    pub insertions: i64,
    pub deletions: i64,
}

pub(crate) fn churn_row(
    rel: &str,
    unit: &str,
    counts: ChurnCounts,
    last: &str,
    score: f64,
) -> Value {
    Value::object(vec![
        ("file_path".into(), Value::String(rel.into())),
        ("unit_name".into(), Value::String(unit.into())),
        ("commit_count".into(), Value::Int(counts.commits)),
        ("distinct_authors".into(), Value::Int(counts.authors)),
        ("total_insertions".into(), Value::Int(counts.insertions)),
        ("total_deletions".into(), Value::Int(counts.deletions)),
        (
            "last_changed".into(),
            if last.is_empty() {
                Value::Null
            } else {
                Value::String(last.into())
            },
        ),
        ("churn_score".into(), Value::Float(score)),
    ])
}

pub(crate) fn unit_obj(rel: &str, u: &CodeUnit, hash: &str) -> Value {
    Value::object(vec![
        ("id".into(), Value::String(extract::unit_id(rel, u))),
        ("file_path".into(), Value::String(rel.into())),
        ("name".into(), Value::String(u.name.clone())),
        ("unit_type".into(), Value::String(u.unit_type.clone())),
        ("line_start".into(), Value::Int(u.line_start as i64)),
        ("line_end".into(), Value::Int(u.line_end as i64)),
        ("content_hash".into(), Value::String(hash.into())),
    ])
}

/// Code that lives under a test-support directory (`tests/`, `fixtures/`, `testdata/`, ...)
/// without being a test file itself: fixtures, sample projects, mocks, helpers.
/// `risk_map` and `test_gaps` leave it out when `exclude_tests` is on.
pub(crate) fn is_test_support_path(path: &str) -> bool {
    const DIRS: [&str; 10] = [
        "tests",
        "test",
        "__tests__",
        "testdata",
        "test_data",
        "fixtures",
        "__fixtures__",
        "__mocks__",
        "spec",
        "testing",
    ];
    let mut parts: Vec<&str> = path.split('/').collect();
    parts.pop();
    parts
        .iter()
        .any(|d| DIRS.iter().any(|t| d.eq_ignore_ascii_case(t)))
}

/// Default `depth` for `impact` and `diff_impact`.
pub const DEFAULT_IMPACT_DEPTH: usize = 2;

pub(crate) fn is_test_unit_type(unit_type: &str) -> bool {
    unit_type == "test_case" || unit_type == "test_suite"
}

pub(crate) fn is_test_unit_row(unit: &Value) -> bool {
    unit.get("unit_type")
        .and_then(|v| v.as_str())
        .is_some_and(is_test_unit_type)
}

/// One classifier for "this path is a test file".
/// Cargo integration tests are any `.rs` file under the top-level `tests/` directory.
pub(crate) fn looks_like_test(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let ext_ok = |suffix: &str| name.ends_with(suffix);
    (name.starts_with("test_") && name.ends_with(".py"))
        || name.ends_with("_test.py")
        || name.ends_with("_test.go")
        || name.ends_with("_test.rs")
        || name.ends_with("_test.dart")
        || name.ends_with("_spec.rb")
        || (name.starts_with("test_") && name.ends_with(".rb"))
        || ext_ok(".test.js")
        || ext_ok(".test.jsx")
        || ext_ok(".test.ts")
        || ext_ok(".test.tsx")
        || ext_ok(".spec.js")
        || ext_ok(".spec.jsx")
        || ext_ok(".spec.ts")
        || ext_ok(".spec.tsx")
        || name.ends_with("Test.cs")
        || name.ends_with("Tests.cs")
        || name.ends_with("Test.java")
        || (name.starts_with("Test") && name.ends_with(".java"))
        || name.ends_with("Test.kt")
        || name.ends_with("Test.swift")
        || name.ends_with("Tests.swift")
        || name.ends_with("Test.php")
        || rust_integration_test(path, name)
}

fn rust_integration_test(path: &str, name: &str) -> bool {
    if !name.ends_with(".rs") {
        return false;
    }
    // `tests/` of the root crate, or of any crate in a workspace (`crates/a/tests/it.rs`); a
    // `tests` module inside `src/` is part of its crate's code.
    let normalized = path.replace('\\', "/");
    let segs: Vec<&str> = normalized.split('/').collect();
    let dirs = &segs[..segs.len().saturating_sub(1)];
    match dirs.iter().position(|s| *s == "tests") {
        Some(t) => !dirs[..t].contains(&"src"),
        None => false,
    }
}

/// Suffix map of code paths so an import resolves without scanning every unit.
pub(crate) struct ImportPathIndex {
    by_suffix: HashMap<String, Vec<String>>,
}

impl ImportPathIndex {
    pub(crate) fn from_units(units: &[Value]) -> Self {
        let mut seen = BTreeSet::new();
        let mut paths = Vec::new();
        for unit in units {
            if let Some(path) = unit.get("file_path").and_then(|v| v.as_str()) {
                if seen.insert(path) {
                    paths.push(path.to_string());
                }
            }
        }
        let mut by_suffix: HashMap<String, Vec<String>> = HashMap::new();
        for path in &paths {
            let normalized = path.replace('\\', "/");
            let mut rest = normalized.as_str();
            loop {
                by_suffix
                    .entry(rest.to_string())
                    .or_default()
                    .push(path.clone());
                if let Some((_, tail)) = rest.split_once('/') {
                    rest = tail;
                } else {
                    break;
                }
            }
        }
        Self { by_suffix }
    }

    pub(crate) fn files_for_module(&self, module_path: &str) -> &[String] {
        if module_path.is_empty() {
            return &[];
        }
        let mut key = String::with_capacity(module_path.len() + 3);
        for c in module_path.chars() {
            if c == '.' {
                key.push('/');
            } else {
                key.push(c);
            }
        }
        key.push_str(".py");
        self.by_suffix
            .get(&key)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }
}

pub(crate) fn resolved_import_files(deps: &[Dep], units: &[Value]) -> BTreeSet<String> {
    resolve_deps(deps, &ImportPathIndex::from_units(units))
}

pub(crate) fn resolve_deps(deps: &[Dep], index: &ImportPathIndex) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for dep in deps {
        let Some(module) = dep.module_path.as_deref() else {
            continue;
        };
        for path in index.files_for_module(module) {
            out.insert(path.clone());
        }
    }
    out
}

pub(crate) fn bare_name_index(units: &[Value]) -> BTreeMap<String, Vec<(String, String)>> {
    let mut index: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for u in units {
        let id = u.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let name = u.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let path = u.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
        if id.is_empty() {
            continue;
        }
        let bare = name.rsplit('.').next().unwrap_or(name);
        index
            .entry(name.to_string())
            .or_default()
            .push((id.to_string(), path.to_string()));
        if bare != name {
            index
                .entry(bare.to_string())
                .or_default()
                .push((id.to_string(), path.to_string()));
        }
    }
    index
}

pub(crate) fn match_dep(
    from_file: &str,
    dep: &Dep,
    units: &[Value],
    resolved: &BTreeSet<String>,
    index: &BTreeMap<String, Vec<(String, String)>>,
) -> Vec<String> {
    let mut matched = Vec::new();
    if matches!(dep.dep_type.as_str(), "tainted_import" | "dynamic_import") {
        if let Some(module) = dep.module_path.as_deref() {
            for u in units {
                let path = u.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
                let path_ok = extract::matches_import_path(path, module)
                    || extract::matches_relative_import(from_file, path, module);
                if path_ok {
                    if let Some(id) = u.get("id").and_then(|v| v.as_str()) {
                        matched.push(id.to_string());
                    }
                }
            }
        }
        return matched;
    }
    if let Some(module) = dep.module_path.as_deref() {
        if let Some(cands) = index.get(&dep.name) {
            for (id, path) in cands {
                let path_ok = extract::matches_import_path(path, module)
                    || extract::matches_relative_import(from_file, path, module);
                if path_ok {
                    matched.push(id.clone());
                }
            }
        }
    }
    if matched.is_empty() && dep.module_path.is_none() {
        if let Some(cands) = index.get(&dep.name) {
            for (id, path) in cands {
                if !resolved.is_empty() && !resolved.contains(path) {
                    continue;
                }
                matched.push(id.clone());
            }
        }
    }
    matched
}

pub(crate) fn commits_from_store(doc: &Value) -> Vec<crate::git::Commit> {
    let commits = doc
        .get("commits")
        .and_then(|v| v.as_array())
        .map(|a| a.to_vec())
        .unwrap_or_default();
    let files = doc
        .get("commit_files")
        .and_then(|v| v.as_array())
        .map(|a| a.to_vec())
        .unwrap_or_default();
    let mut by_hash: BTreeMap<String, Vec<crate::git::GitFile>> = BTreeMap::new();
    for row in files {
        let hash = row
            .get("hash")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if hash.is_empty() {
            continue;
        }
        by_hash.entry(hash).or_default().push(crate::git::GitFile {
            path: row
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            insertions: row.get("insertions").and_then(|v| v.as_i64()).unwrap_or(0),
            deletions: row.get("deletions").and_then(|v| v.as_i64()).unwrap_or(0),
        });
    }
    commits
        .into_iter()
        .filter_map(|row| {
            let hash = row.get("hash").and_then(|v| v.as_str())?.to_string();
            Some(crate::git::Commit {
                hash: hash.clone(),
                author: row
                    .get("author")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                author_email: row
                    .get("author_email")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                date: row
                    .get("date")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                message: row
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                files: by_hash.remove(&hash).unwrap_or_default(),
            })
        })
        .collect()
}

pub(crate) fn path_stem(path: &str) -> &str {
    let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
    base.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(base)
}

pub(crate) fn stem_score(source: &str, test_file: &str) -> f64 {
    let source_stem = path_stem(source);
    let test_stem = path_stem(test_file);
    let mut score = if test_stem == source_stem {
        1.0
    } else if !source_stem.is_empty()
        && (test_stem.contains(source_stem) || source_stem.contains(test_stem))
    {
        0.5
    } else {
        0.1
    };
    let source_dir = source.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
    let test_dir = test_file.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
    if !source_dir.is_empty() && !test_dir.is_empty() {
        let source_last = source_dir.rsplit('/').next().unwrap_or(source_dir);
        let test_last = test_dir.rsplit('/').next().unwrap_or(test_dir);
        if source_last == test_last {
            score = (score + 0.3_f64).min(1.0);
        }
    }
    score
}

const GIT_POOL: usize = 8;

/// Run `work` on a pool of at most 8 threads. Results stay in input order.
pub(crate) fn pool_map<T, R, F>(items: &[T], work: F) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync,
{
    let n = items.len();
    if n == 0 {
        return Vec::new();
    }
    let workers = n.min(GIT_POOL);
    let next = AtomicUsize::new(0);
    let slots: Mutex<Vec<Option<R>>> = Mutex::new((0..n).map(|_| None).collect());
    thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= n {
                    break;
                }
                let value = work(&items[i]);
                let mut guard = slots.lock().expect("git pool");
                guard[i] = Some(value);
            });
        }
    });
    slots
        .into_inner()
        .expect("git pool")
        .into_iter()
        .map(|slot| slot.expect("pool slot filled"))
        .collect()
}

pub(crate) fn unit_log_tasks(
    files: &[String],
    units_by_file: &BTreeMap<String, Vec<CodeUnit>>,
) -> Vec<(String, String, String)> {
    let mut tasks = Vec::new();
    for rel in files {
        let Some(units) = units_by_file.get(rel) else {
            continue;
        };
        for unit in units {
            if unit.unit_type != "function" && unit.unit_type != "async_function" {
                continue;
            }
            let bare = unit
                .name
                .rsplit('.')
                .next()
                .unwrap_or(&unit.name)
                .to_string();
            tasks.push((rel.clone(), unit.name.clone(), bare));
        }
    }
    tasks
}

pub(crate) fn code_unit_from_row(row: &Value) -> CodeUnit {
    CodeUnit {
        file_path: row
            .get("file_path")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        name: row
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        unit_type: row
            .get("unit_type")
            .and_then(|v| v.as_str())
            .unwrap_or("function")
            .to_string(),
        line_start: row.get("line_start").and_then(|v| v.as_i64()).unwrap_or(1) as usize,
        line_end: row.get("line_end").and_then(|v| v.as_i64()).unwrap_or(1) as usize,
    }
}

/// Feature-branch pairs from `merge-base(main|master)..HEAD`. `main` and `master` stay empty.
pub(crate) fn fill_branch_co_changes(git: &GitAnalyzer, doc: &mut Value) {
    doc.insert("branch_co_changes", Value::Array(Vec::new()));
    let branch = match git.current_branch() {
        Ok(name) => name,
        Err(_) => {
            store::meta_set(doc, "branch_coupling_commits", "0");
            return;
        }
    };
    if branch == "main" || branch == "master" {
        store::meta_set(doc, "branch_coupling_commits", "0");
        return;
    }
    let Some(base) = ["main", "master"]
        .into_iter()
        .find(|name| git.branch_exists(name))
    else {
        store::meta_set(doc, "branch_coupling_commits", "0");
        return;
    };
    let filled = (|| {
        let mb = git.merge_base(base)?;
        let commits = git.parse_log_range(&format!("{mb}..HEAD"))?;
        Ok::<_, crate::git::GitError>(commits)
    })();
    match filled {
        Ok(commits) => {
            store::meta_set(doc, "branch_coupling_commits", &commits.len().to_string());
            doc.insert(
                "branch_co_changes",
                Value::Array(co_changes_of(&commits, 1)),
            );
        }
        Err(_) => store::meta_set(doc, "branch_coupling_commits", "0"),
    }
}

pub(crate) fn co_changes_of(commits: &[crate::git::Commit], min_count: i64) -> Vec<Value> {
    let mut counts: BTreeMap<(String, String), (i64, String)> = BTreeMap::new();
    for c in commits {
        let mut paths: Vec<String> = c.files.iter().map(|f| f.path.clone()).collect();
        paths.sort();
        paths.dedup();
        if paths.len() < 2 || paths.len() > 50 {
            continue;
        }
        for i in 0..paths.len() {
            for j in (i + 1)..paths.len() {
                let key = (paths[i].clone(), paths[j].clone());
                let slot = counts.entry(key).or_insert((0, String::new()));
                slot.0 += 1;
                if c.date > slot.1 {
                    slot.1 = c.date.clone();
                }
            }
        }
    }
    let mut rows = Vec::new();
    for ((a, b), (n, date)) in counts {
        if n >= min_count {
            rows.push(Value::object(vec![
                ("file_a".into(), Value::String(a)),
                ("file_b".into(), Value::String(b)),
                ("co_commit_count".into(), Value::Int(n)),
                ("last_co_commit".into(), Value::String(date)),
            ]));
        }
    }
    rows.sort_by(|a, b| {
        let na = a
            .get("co_commit_count")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let nb = b
            .get("co_commit_count")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        nb.cmp(&na)
    });
    rows
}

pub(crate) fn walk_code(root: &Path) -> Vec<String> {
    const MAX_WALK_FILES: usize = 50_000;
    let Ok(canon_root_raw) = fs::canonicalize(root) else {
        return Vec::new();
    };
    let canon_root = crate::velum::root::strip_verbatim_prefix(&canon_root_raw);
    let mut out = Vec::new();
    let mut stack = vec![canon_root.clone()];
    while let Some(dir) = stack.pop() {
        if out.len() >= MAX_WALK_FILES {
            break;
        }
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for ent in rd.flatten() {
            if out.len() >= MAX_WALK_FILES {
                break;
            }
            let path = ent.path();
            let name = ent.file_name().to_string_lossy().to_string();
            if name.starts_with('.')
                || matches!(
                    name.as_str(),
                    "target"
                        | "node_modules"
                        | "__pycache__"
                        | "venv"
                        | "dist"
                        | "build"
                        | "vendor"
                )
            {
                continue;
            }
            // Reject symlinks and Windows NTFS directory junctions/reparse points BEFORE
            // descending or reading, and enforce canonical containment inside `canon_root`.
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if crate::os_trust::is_symlink_or_reparse(&meta) {
                continue;
            }
            let Ok(canon_raw) = fs::canonicalize(&path) else {
                continue;
            };
            let canon_path = crate::velum::root::strip_verbatim_prefix(&canon_raw);
            if !crate::corpus_guard::is_within_root(&canon_path, &canon_root) {
                continue;
            }
            if meta.is_dir() {
                // Never cross into nested standalone `.git` repositories.
                if path != canon_root && path.join(".git").exists() {
                    continue;
                }
                stack.push(path);
            } else if meta.is_file() {
                if let Ok(rel) = path.strip_prefix(&canon_root) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
    out
}
