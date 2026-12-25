//! The map follows HEAD. A read tool on a snapshot analysed at an older commit first brings it
//! up to date with the incremental `update` (changed files re-indexed, the commits in between
//! read with one `git log old..HEAD`), so no agent has to call `update` after a commit. The
//! reply says so in `map_refreshed`. When the map is still behind after the call (an `update`
//! job is catching up, `auto_update: false`, or the refresh failed), the reply carries
//! `behind_commits`, `analysed_at`, and `map_age` (plus `auto_update_job_id` while a job runs).
//! A current map adds nothing to the reply and costs one read of `.git/HEAD`.

use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

/// Format Unix epoch seconds as ISO-8601 UTC (`YYYY-MM-DDTHH:MM:SSZ`), std-only.
pub(crate) fn unix_to_iso_utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let h = rem / 3600;
    let m = (rem % 3600) / 60;
    let s = rem % 60;
    // Civil date from days since 1970-01-01 (Howard Hinnant algorithm).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}

/// Current UTC time as ISO-8601 (`YYYY-MM-DDTHH:MM:SSZ`).
pub(crate) fn now_iso_utc() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    unix_to_iso_utc(secs)
}

/// File modification time as ISO-8601 UTC, used as fallback for snapshots written before
/// `analyzed_at` was stored in `meta`.
pub(crate) fn file_mtime_iso_utc(path: &Path) -> Option<String> {
    let secs = fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs();
    Some(unix_to_iso_utc(secs))
}

/// When a snapshot was last analysed: `meta.analyzed_at`, else the snapshot file's mtime.
pub(crate) fn analysed_at_of(doc: &Value, snapshot_path: &Path) -> Option<String> {
    store::meta_get(doc, "analyzed_at")
        .filter(|s| !s.is_empty())
        .or_else(|| file_mtime_iso_utc(snapshot_path))
}

/// Coarse estimate for how long a catch-up refresh will take, based on commits behind.
pub(crate) fn refresh_estimate(behind: Option<u64>) -> &'static str {
    match behind {
        Some(n) if n <= 20 => "10 s",
        Some(n) if n <= 200 => "20 s",
        _ => "30 s",
    }
}

/// HEAD's commit, read from `.git` without running git (a loose ref or `packed-refs`); works in
/// a linked worktree. `None` when it cannot be read that way.
pub(crate) fn read_head(project: &Path) -> Option<String> {
    let root = git_root(project)?;
    let dotgit = root.join(".git");
    let gitdir = if dotgit.is_dir() {
        dotgit
    } else {
        let text = fs::read_to_string(&dotgit).ok()?;
        root.join(text.lines().find_map(|l| l.strip_prefix("gitdir:"))?.trim())
    };
    let common = match fs::read_to_string(gitdir.join("commondir")) {
        Ok(rel) => gitdir.join(rel.trim()),
        Err(_) => gitdir.clone(),
    };
    let text = fs::read_to_string(gitdir.join("HEAD")).ok()?;
    let text = text.trim();
    let Some(name) = text.strip_prefix("ref:").map(str::trim) else {
        return Some(text.to_string()).filter(|s| s.len() >= 40);
    };
    for dir in [&gitdir, &common] {
        if let Ok(sha) = fs::read_to_string(dir.join(name)) {
            return Some(sha.trim().to_string()).filter(|s| s.len() >= 40);
        }
    }
    let packed = fs::read_to_string(common.join("packed-refs")).ok()?;
    packed.lines().find_map(|l| {
        l.strip_suffix(name)
            .map(|sha| sha.trim().to_string())
            .filter(|sha| sha.len() >= 40)
    })
}

/// The first ten characters of a commit id.
pub(crate) fn short_sha(sha: &str) -> &str {
    sha.get(..10).unwrap_or(sha)
}

/// "analysed at 59b79140e6, HEAD 1a2b3c4d5e, 160 commits behind".
pub(crate) fn age_text(analysed: &str, head: &str, behind: Option<u64>) -> String {
    let at = if analysed.is_empty() {
        "analysed at an unrecorded commit".to_string()
    } else {
        format!("analysed at {}", short_sha(analysed))
    };
    let count = match behind {
        Some(1) => "1 commit behind".to_string(),
        Some(n) => format!("{n} commits behind"),
        None => "behind by an unknown number of commits".to_string(),
    };
    format!("{at}, HEAD {}, {count}", short_sha(head))
}

/// Structured staleness fields attached to any answer served from a map behind HEAD.
pub(crate) fn behind_fields(
    map_age: String,
    behind: Option<u64>,
    analysed_at: Option<String>,
    job_id: Option<String>,
) -> Vec<(&'static str, Value)> {
    let mut out = vec![("map_age", Value::String(map_age))];
    if let Some(n) = behind {
        out.push(("behind_commits", Value::Int(n as i64)));
    }
    if let Some(ts) = analysed_at {
        out.push(("analysed_at", Value::String(ts)));
    }
    if let Some(id) = job_id {
        out.push(("auto_update_job_id", Value::String(id)));
    }
    out
}

impl Engine {
    /// How long an MCP read call waits for an incremental refresh before answering from the
    /// old map while the job finishes in the background. Honors `CHISEL_MCP_WAIT_SECS` when
    /// set; otherwise 8 s so small refreshes finish inline and large catch-ups do not stall.
    pub(super) fn refresh_wait(&self) -> std::time::Duration {
        match std::env::var("CHISEL_MCP_WAIT_SECS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
        {
            Some(secs) => std::time::Duration::from_secs(secs.min(600)),
            None => std::time::Duration::from_secs(8),
        }
    }

    /// `update` of the whole map, whatever folder or file list the last call was scoped to (a
    /// read call's `directory` stays on the engine; an update scoped to it would drop every other
    /// file from the snapshot).
    pub(crate) fn update_whole(&mut self) -> Result<Value, String> {
        let directory = self.directory.take();
        let only = self.only_files.take();
        let result = self.update();
        self.directory = directory;
        self.only_files = only;
        result
    }

    /// HEAD of this checkout: read from `.git`, else asked of git.
    pub(crate) fn head_now(&self) -> Option<String> {
        read_head(&self.project_dir).or_else(|| self.git.head_sha().ok())
    }

    /// When a read tool targets a linked worktree and main's snapshot is behind main's HEAD,
    /// bring main up to date (inline when cheap, else as a background update job) so main's
    /// map does not fall behind across worktree-only sessions and overlays stay tiny.
    /// Returns `Some(job_id)` if main's catch-up is still running in the background.
    pub(super) fn refresh_main_for_worktree(&mut self, name: &str, args: &Value) -> Option<String> {
        if !FIRST_USE_TOOLS.contains(&name)
            || !self.shards.is_empty()
            || self.shard_view.is_some()
            || self.overlay_base.is_some()
            || first_missing_required(name, args).is_some()
            || args.get("auto_update").and_then(|v| v.as_bool()) == Some(false)
        {
            return None;
        }
        let _ = self.store.reload();
        if !self.analyzed() {
            return None;
        }
        let head = self.head_now()?;
        let analysed = store::meta_get(&self.store.doc, "analyzed_head").unwrap_or_default();
        if analysed == head {
            return None;
        }
        let outcome = if self.inline_jobs || self.call_budget.is_none() {
            self.update_whole()
        } else {
            let wait = self.refresh_wait();
            let directory = self.directory.take();
            let started = self.run_bounded("update", wait);
            self.directory = directory;
            started
        };
        match outcome {
            Ok(v)
                if matches!(
                    v.get("status").and_then(|s| s.as_str()),
                    Some("queued" | "running")
                ) =>
            {
                v.get("job_id")
                    .and_then(|s| s.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
            }
            Ok(_) => {
                let _ = self.store.reload();
                None
            }
            Err(_) => None,
        }
    }

    /// Before a read tool answers on the main checkout: when HEAD has moved since the snapshot
    /// was analysed, bring the snapshot up to date (CLI and HTTP inline; MCP as an `update` job
    /// waited for up to `refresh_wait`). Returns the reply fields to add: `map_refreshed` when
    /// this call caught up; `map_age`, `behind_commits`, `analysed_at` (and `auto_update_job_id`
    /// while a job runs) when the answer still comes from an old map; nothing when current.
    pub(super) fn follow_head(&mut self, name: &str, args: &Value) -> Vec<(&'static str, Value)> {
        if !FIRST_USE_TOOLS.contains(&name)
            || !self.shards.is_empty()
            || self.shard_view.is_some()
            || self.overlay_base.is_some()
            || first_missing_required(name, args).is_some()
        {
            return Vec::new();
        }
        let _ = self.store.reload();
        if !self.analyzed() {
            return Vec::new();
        }
        let Some(head) = self.head_now() else {
            return Vec::new();
        };
        let analysed = store::meta_get(&self.store.doc, "analyzed_head").unwrap_or_default();
        if analysed == head {
            return Vec::new();
        }
        let analysed_at = analysed_at_of(&self.store.doc, &self.store.snapshot_path());
        let behind = if analysed.is_empty() {
            None
        } else {
            self.git.count_between(&analysed, &head)
        };
        let age = age_text(&analysed, &head, behind);
        let old_map = "this answer is from the old map";
        if args.get("auto_update").and_then(|v| v.as_bool()) == Some(false) {
            return behind_fields(
                format!("{age}; not refreshed (auto_update false), {old_map}"),
                behind,
                analysed_at,
                None,
            );
        }
        let begun = std::time::Instant::now();
        let outcome = if self.inline_jobs || self.call_budget.is_none() {
            self.update_whole()
        } else {
            let wait = self.refresh_wait();
            let directory = self.directory.take();
            let started = self.run_bounded("update", wait);
            self.directory = directory;
            started
        };
        let v = match outcome {
            Err(e) => {
                return behind_fields(
                    format!("{age}; the refresh failed ({e}), {old_map}"),
                    behind,
                    analysed_at,
                    None,
                )
            }
            Ok(v) => v,
        };
        match v.get("status").and_then(|s| s.as_str()) {
            Some("queued" | "running") => {
                let id = v
                    .get("job_id")
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string();
                let job_status = self.tool_name("job_status");
                let me = self.tool_name(name);
                let est = refresh_estimate(behind);
                behind_fields(
                    format!("{age}; update job {id} started: about {est}; ask again in {est}, {old_map}. Call {job_status} with job_id {id} once it ends, then {me} again."),
                    behind,
                    analysed_at,
                    Some(id),
                )
            }
            Some("error" | "git_error" | "failed" | "cancelled") => {
                let why = v
                    .get("message")
                    .or_else(|| v.get("summary"))
                    .and_then(|s| s.as_str())
                    .unwrap_or("no cause given");
                behind_fields(
                    format!("{age}; the refresh failed ({why}), {old_map}"),
                    behind,
                    analysed_at,
                    None,
                )
            }
            _ => {
                let _ = self.store.reload();
                let now = store::meta_get(&self.store.doc, "analyzed_head").unwrap_or_default();
                if now != head {
                    let left = self.git.count_between(&now, &head);
                    let now_at = analysed_at_of(&self.store.doc, &self.store.snapshot_path());
                    return behind_fields(
                        format!(
                            "{}; the refresh did not reach HEAD, {old_map}",
                            age_text(&now, &head, left)
                        ),
                        left,
                        now_at,
                        None,
                    );
                }
                let files = v.get("files_updated").and_then(|n| n.as_i64()).unwrap_or(0);
                let commits = v.get("new_commits").and_then(|n| n.as_i64()).unwrap_or(0);
                let ms = begun.elapsed().as_millis();
                vec![(
                    "map_refreshed",
                    Value::String(format!(
                        "the map was {age}; brought up to date in {ms} ms ({files} files re-indexed, {commits} commits read)"
                    )),
                )]
            }
        }
    }
}
