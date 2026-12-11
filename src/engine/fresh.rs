//! The map follows HEAD. A read tool on a snapshot analysed at an older commit first brings it
//! up to date with the incremental `update` (changed files re-indexed, the commits in between
//! read with one `git log old..HEAD`), so no agent has to call `update` after a commit. The
//! reply says so in `map_refreshed`. When the map is still behind after the call (an `update`
//! job is catching up, `auto_update: false`, or the refresh failed), the reply carries
//! `map_age`: the analysed commit, HEAD, and how many commits lie between. A current map adds
//! nothing to the reply and costs one read of `.git/HEAD`.

use super::*;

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

impl Engine {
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

    /// Before a read tool answers: when HEAD has moved since the snapshot was analysed, bring the
    /// snapshot up to date (CLI and HTTP inline; MCP as an `update` job waited for up to the
    /// first-use wait). Returns the reply fields to add: `map_refreshed` when this call caught
    /// up; `map_age` when the answer still comes from a map behind HEAD (with
    /// `auto_update_job_id` while a job catches up); nothing when the map is current or the call
    /// does not read the map.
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
        let behind = if analysed.is_empty() {
            None
        } else {
            self.git.count_between(&analysed, &head)
        };
        let age = age_text(&analysed, &head, behind);
        let old_map = "this answer is from the old map";
        let behind_field = |text: String| vec![("map_age", Value::String(text))];
        if args.get("auto_update").and_then(|v| v.as_bool()) == Some(false) {
            return behind_field(format!(
                "{age}; not refreshed (auto_update false), {old_map}"
            ));
        }
        let begun = std::time::Instant::now();
        let outcome = if self.inline_jobs || self.call_budget.is_none() {
            self.update_whole()
        } else {
            let wait = self.first_use_wait();
            let directory = self.directory.take();
            let started = self.run_bounded("update", wait);
            self.directory = directory;
            started
        };
        let v = match outcome {
            Err(e) => return behind_field(format!("{age}; the refresh failed ({e}), {old_map}")),
            Ok(v) => v,
        };
        match v.get("status").and_then(|s| s.as_str()) {
            Some("queued" | "running") => {
                let id = v.get("job_id").and_then(|s| s.as_str()).unwrap_or("");
                let job_status = self.tool_name("job_status");
                let me = self.tool_name(name);
                vec![
                    ("map_age", Value::String(format!("{age}; update job {id} is catching up, {old_map}. Call {job_status} with job_id {id} (it waits until the job ends), then {me} again."))),
                    ("auto_update_job_id", Value::String(id.to_string())),
                ]
            }
            Some("error" | "git_error" | "failed" | "cancelled") => {
                let why = v
                    .get("message")
                    .or_else(|| v.get("summary"))
                    .and_then(|s| s.as_str())
                    .unwrap_or("no cause given");
                behind_field(format!("{age}; the refresh failed ({why}), {old_map}"))
            }
            _ => {
                let _ = self.store.reload();
                let now = store::meta_get(&self.store.doc, "analyzed_head").unwrap_or_default();
                if now != head {
                    let left = self.git.count_between(&now, &head);
                    return behind_field(format!(
                        "{}; the refresh did not reach HEAD, {old_map}",
                        age_text(&now, &head, left)
                    ));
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
