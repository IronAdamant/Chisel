use super::*;
use crate::extract::{self, CodeUnit};
use crate::git::{self, GitAnalyzer};
use crate::hash::sha256_hex;
use crate::impact::{self};
use crate::json::Value;
use crate::store::{self};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

struct HashedFile {
    hash: String,
    mtime: f64,
    mtime_ns: i64,
    size: i64,
}

impl HashedFile {
    fn from_path(path: &std::path::Path, content: &[u8]) -> Self {
        let meta = fs::metadata(path).ok();
        let mtime_ns = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos() as i64)
            .unwrap_or(0);
        let mtime = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        let size = meta.map(|m| m.len() as i64).unwrap_or(content.len() as i64);
        Self {
            hash: sha256_hex(content),
            mtime,
            mtime_ns,
            size,
        }
    }

    /// Stamp without reading the file; the caller supplies the hash it knows.
    fn from_stat(path: &std::path::Path) -> Option<Self> {
        let meta = fs::metadata(path).ok()?;
        let since = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        Some(Self {
            hash: String::new(),
            mtime: since.as_secs_f64(),
            mtime_ns: since.as_nanos() as i64,
            size: meta.len() as i64,
        })
    }

    fn row(&self, rel: &str) -> Value {
        Value::object(vec![
            ("file_path".into(), Value::String(rel.to_string())),
            ("hash".into(), Value::String(self.hash.clone())),
            ("mtime".into(), Value::Float(self.mtime)),
            ("mtime_ns".into(), Value::Int(self.mtime_ns)),
            ("size".into(), Value::Int(self.size)),
        ])
    }
}

#[derive(Default)]
struct FileChurnAcc {
    dates: Vec<String>,
    ins: i64,
    del: i64,
    authors: BTreeSet<String>,
    last: String,
    count: i64,
}

fn disk_mtime(path: &std::path::Path) -> (i64, i64, f64) {
    let meta = fs::metadata(path).ok();
    let mtime_ns = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0);
    let mtime = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    let size = meta.map(|m| m.len() as i64).unwrap_or(-1);
    (mtime_ns, size, mtime)
}

fn disk_unchanged(path: &std::path::Path, mtime_ns: i64, size: i64, mtime: f64) -> bool {
    let (cur_ns, cur_size, cur_mtime) = disk_mtime(path);
    if cur_size != size {
        return false;
    }
    if mtime_ns > 0 && cur_ns == mtime_ns {
        return true;
    }
    mtime >= 0.0 && (cur_mtime - mtime).abs() <= 1e-3
}

fn hashes_match_disk(project: &std::path::Path, files: &[String], rows: &[Value]) -> bool {
    if rows.len() != files.len() {
        return false;
    }
    let mut have: HashMap<&str, (i64, i64, f64)> = HashMap::with_capacity(rows.len());
    for row in rows {
        let Some(path) = row.get("file_path").and_then(|v| v.as_str()) else {
            return false;
        };
        let mtime_ns = row.get("mtime_ns").and_then(|v| v.as_i64()).unwrap_or(0);
        let size = row.get("size").and_then(|v| v.as_i64()).unwrap_or(-1);
        let mtime = row.get("mtime").and_then(|v| v.as_f64()).unwrap_or(-1.0);
        have.insert(path, (mtime_ns, size, mtime));
    }
    if have.len() != files.len() {
        return false;
    }
    for rel in files {
        let Some((mtime_ns, size, mtime)) = have.get(rel.as_str()) else {
            return false;
        };
        if !disk_unchanged(&project.join(rel), *mtime_ns, *size, *mtime) {
            return false;
        }
    }
    true
}

impl Engine {
    pub fn analyze(&mut self) -> Result<Value, String> {
        if !self.shards.is_empty() && self.only_files.is_none() {
            return self.analyze_all_shards();
        }
        extract::clear_extractor_warnings();
        if let Some(id) = self.active_job.clone() {
            if let Ok(ms) = std::env::var("CHISEL_JOB_PACE_MS") {
                if let Ok(n) = ms.parse::<u64>() {
                    thread::sleep(Duration::from_millis(n));
                }
            }
            // Past the time limit the job's thread reports it failed; it is not a cancel.
            if job_over_time(&id) {
                return Ok(Value::object(vec![(
                    "status".into(),
                    Value::String("cancelled".into()),
                )]));
            }
            if job_should_stop(&id, self.store.dir()) {
                self.note_job(&id, "cancelled", 0);
                return Ok(Value::object(vec![(
                    "status".into(),
                    Value::String("cancelled".into()),
                )]));
            }
        }
        let git = self.git.fork();
        let files = self.scan_code_files(&git);
        if let Some(summary) = self.cached_analyze(&git, &files) {
            return Ok(summary);
        }
        // The history streams need only the file list, so they run while units are extracted.
        // Above 2000 files there is no function churn, and blame alone stays per file: reading a
        // deep history in full would not be cheaper than that.
        let prefetch = (self.history_stream && files.len() <= 2000).then(|| {
            let (git, files) = (git.fork(), files.clone());
            thread::spawn(move || history_churn::prefetch(&git, &files, true))
        });
        let commits = git.parse_log().unwrap_or_default();
        let mut units_by_file: BTreeMap<String, Vec<CodeUnit>> = BTreeMap::new();
        let mut all_units = Vec::new();
        let mut hashed: Vec<HashedFile> = Vec::with_capacity(files.len());
        let mut last_noted_pct: i64 = -1;
        for (index, rel) in files.iter().enumerate() {
            if let Some(id) = self.active_job.clone() {
                let pct = ((index as i64) * 100 / (files.len() as i64).max(1)).min(99);
                // Progress lives in memory for fast in-process reads; persist to the snapshot
                // on entering `running` and at 10% milestones (plus first >0%) so another
                // process calling `job-status` observes live progress without writing per file.
                if index == 0 || (last_noted_pct == 0 && pct > 0) || pct >= last_noted_pct + 10 {
                    self.note_job(&id, "running", pct);
                    last_noted_pct = pct;
                } else {
                    set_job(&id, "running", pct);
                }
                if let Ok(ms) = std::env::var("CHISEL_JOB_PACE_MS") {
                    if let Ok(n) = ms.parse::<u64>() {
                        thread::sleep(Duration::from_millis(n));
                    }
                }
                if job_over_time(&id) {
                    return Ok(Value::object(vec![(
                        "status".into(),
                        Value::String("cancelled".into()),
                    )]));
                }
                if job_should_stop(&id, self.store.dir()) {
                    self.note_job(&id, "cancelled", pct);
                    return Ok(Value::object(vec![
                        ("status".into(), Value::String("cancelled".into())),
                        ("progress_pct".into(), Value::Int(pct)),
                    ]));
                }
            }
            let abs = self.project_dir.join(rel);
            let content = fs::read(&abs).unwrap_or_default();
            let text = String::from_utf8_lossy(&content);
            let units = extract::extract_code_units_in(
                rel,
                &text,
                Some(&self.project_dir),
                self.allow_repo_extractor,
            );
            let hashed_file = HashedFile::from_path(&abs, &content);
            for u in &units {
                all_units.push(unit_obj(rel, u, &hashed_file.hash));
            }
            units_by_file.insert(rel.clone(), units);
            hashed.push(hashed_file);
        }
        self.store.doc.insert("code_units", Value::Array(all_units));

        let mut commit_rows = Vec::new();
        let mut file_rows = Vec::new();
        for c in &commits {
            commit_rows.push(Value::object(vec![
                ("hash".into(), Value::String(c.hash.clone())),
                ("author".into(), Value::String(c.author.clone())),
                ("author_email".into(), Value::String(c.author_email.clone())),
                ("date".into(), Value::String(c.date.clone())),
                ("message".into(), Value::String(c.message.clone())),
            ]));
            for f in &c.files {
                file_rows.push(Value::object(vec![
                    ("hash".into(), Value::String(c.hash.clone())),
                    ("path".into(), Value::String(f.path.clone())),
                    ("insertions".into(), Value::Int(f.insertions)),
                    ("deletions".into(), Value::Int(f.deletions)),
                    ("date".into(), Value::String(c.date.clone())),
                    ("author".into(), Value::String(c.author.clone())),
                ]));
            }
        }
        self.store.doc.insert("commits", Value::Array(commit_rows));
        self.store
            .doc
            .insert("commit_files", Value::Array(file_rows));

        let now = impact::now_unix();
        let mut churn_rows = Vec::new();
        let mut file_churn: HashMap<&str, FileChurnAcc> = HashMap::new();
        for c in &commits {
            let parsed = impact::parse_iso_unix(&c.date).is_some();
            let mut seen = HashSet::new();
            for f in &c.files {
                if !seen.insert(f.path.as_str()) {
                    continue;
                }
                let acc = file_churn.entry(f.path.as_str()).or_default();
                acc.dates.push(c.date.clone());
                if parsed {
                    acc.count += 1;
                    acc.authors.insert(c.author.clone());
                    acc.ins += f.insertions;
                    acc.del += f.deletions;
                    if acc.last.is_empty() || c.date > acc.last {
                        acc.last = c.date.clone();
                    }
                }
            }
        }
        for rel in &files {
            let acc = file_churn.get(rel.as_str());
            let dates = acc.map(|a| a.dates.clone()).unwrap_or_default();
            let score = impact::churn_score(&dates, now);
            let (count, authors, ins, del, last) = acc
                .map(|a| {
                    (
                        a.count,
                        a.authors.len() as i64,
                        a.ins,
                        a.del,
                        a.last.clone(),
                    )
                })
                .unwrap_or((0, 0, 0, 0, String::new()));
            churn_rows.push(churn_row(
                rel,
                "",
                ChurnCounts {
                    commits: count,
                    authors,
                    insertions: ins,
                    deletions: del,
                },
                &last,
                score,
            ));
        }
        let tasks = if files.len() <= 2000 {
            unit_log_tasks(&files, &units_by_file)
        } else {
            Vec::new()
        };
        let renames = rename_targets(commits.iter().flat_map(|c| {
            c.files
                .iter()
                .map(move |f| (c.hash.as_str(), f.path.as_str()))
        }));
        let prefetched = prefetch.and_then(|p| p.join().ok().flatten());
        let history = history_churn::replay(
            &git,
            &self.project_dir,
            &files,
            &tasks,
            &renames,
            prefetched,
        );
        for (task, func_commits) in tasks.iter().zip(history.logs) {
            let Some(func_commits) = func_commits else {
                continue;
            };
            if func_commits.is_empty() {
                continue;
            }
            let (func_count, author_n, ins, del, last, func_score) =
                unit_churn_from(&func_commits, &task.0);
            churn_rows.push(churn_row(
                &task.0,
                &task.1,
                ChurnCounts {
                    commits: func_count,
                    authors: author_n,
                    insertions: ins,
                    deletions: del,
                },
                &last,
                func_score,
            ));
        }
        self.store.doc.insert("churn", Value::Array(churn_rows));

        let distinct_authors = commits
            .iter()
            .map(|c| c.author.as_str())
            .collect::<BTreeSet<_>>()
            .len();
        let mut adaptive = impact::coupling_threshold(commits.len() as i64);
        if distinct_authors <= 1 {
            adaptive = (adaptive / 2).max(1);
        }
        store::meta_set(
            &mut self.store.doc,
            "co_change_query_min",
            &adaptive.to_string(),
        );
        store::meta_set(
            &mut self.store.doc,
            "distinct_authors",
            &distinct_authors.to_string(),
        );
        self.store.doc.insert(
            "co_changes",
            Value::Array(co_changes_of(&commits, adaptive)),
        );
        fill_branch_co_changes(&git, &mut self.store.doc);

        let mut blame_rows = Vec::new();
        let mut hash_rows = Vec::new();
        for (rel, hashed_file) in files.iter().zip(&hashed) {
            hash_rows.push(hashed_file.row(rel));
        }
        for ((rel, blocks), hashed_file) in files.iter().zip(history.blames).zip(&hashed) {
            for b in blocks {
                blame_rows.push(Value::object(vec![
                    ("file_path".into(), Value::String(rel.clone())),
                    (
                        "content_hash".into(),
                        Value::String(hashed_file.hash.clone()),
                    ),
                    ("line_start".into(), Value::Int(b.line_start as i64)),
                    ("line_end".into(), Value::Int(b.line_end as i64)),
                    ("author".into(), Value::String(b.author)),
                    ("author_email".into(), Value::String(b.author_email)),
                    ("commit_hash".into(), Value::String(b.commit_hash)),
                ]));
            }
        }
        self.store.doc.insert("blame", Value::Array(blame_rows));
        self.store
            .doc
            .insert("file_hashes", Value::Array(hash_rows));

        let (test_units, edges, static_rows) = self.build_tests_and_edges(&files, &units_by_file);
        self.store
            .doc
            .insert("test_units", Value::Array(test_units));
        self.store.doc.insert("test_edges", Value::Array(edges));
        self.store
            .doc
            .insert("static_test_imports", Value::Array(static_rows));
        let imports = self.build_import_edges(&files);
        self.store.doc.insert("import_edges", Value::Array(imports));
        store::meta_set(
            &mut self.store.doc,
            "project_fingerprint",
            &self.project_dir.to_string_lossy(),
        );
        if let Some(latest) = commits.iter().map(|c| c.date.as_str()).max() {
            store::meta_set(&mut self.store.doc, "last_commit_date", latest);
        }
        if let Ok(head) = git.head_sha() {
            store::meta_set(&mut self.store.doc, "analyzed_head", &head);
        }
        store::meta_set(&mut self.store.doc, "analyzed_at", &now_iso_utc());
        store::meta_set(
            &mut self.store.doc,
            "analyzer_version",
            env!("CARGO_PKG_VERSION"),
        );
        self.store.save()?;
        Ok(self.analyze_summary(files.len()))
    }

    /// Second `analyze` with the same tree and HEAD returns the stored summary.
    fn cached_analyze(&self, git: &GitAnalyzer, files: &[String]) -> Option<Value> {
        if self.active_job.is_some() || self.only_files.is_some() {
            return None;
        }
        if self.store.array_len("code_units") == 0 || self.store.array_len("file_hashes") == 0 {
            return None;
        }
        if !hashes_match_disk(&self.project_dir, files, self.store.rows("file_hashes")) {
            return None;
        }
        let Ok(head) = git.head_sha() else {
            return None;
        };
        if store::meta_get(&self.store.doc, "analyzed_head").as_deref() != Some(head.as_str()) {
            return None;
        }
        // A snapshot written by another Chisel version is rebuilt: its edges follow that version's rules.
        if store::meta_get(&self.store.doc, "analyzer_version").as_deref()
            != Some(env!("CARGO_PKG_VERSION"))
        {
            return None;
        }
        Some(self.analyze_summary(files.len()))
    }

    fn analyze_summary(&self, files_scanned: usize) -> Value {
        let test_files = self.test_file_set().len() as i64;
        let mut summary = vec![
            (
                "code_files_scanned".into(),
                Value::Int(files_scanned as i64),
            ),
            (
                "code_units_found".into(),
                Value::Int(self.store.array_len("code_units") as i64),
            ),
            ("test_files_found".into(), Value::Int(test_files)),
            (
                "test_units_found".into(),
                Value::Int(self.store.array_len("test_units") as i64),
            ),
            (
                "test_edges_built".into(),
                Value::Int(self.store.array_len("test_edges") as i64),
            ),
            (
                "commits_parsed".into(),
                Value::Int(self.store.array_len("commits") as i64),
            ),
            ("orphaned_results_cleaned".into(), Value::Int(0)),
            (
                "active_file_locks".into(),
                Value::Int(self.store.array_len("file_locks") as i64),
            ),
        ];
        if let Some(hint) = analyze_hint(test_files) {
            summary.push(("hint".into(), Value::String(hint)));
        }
        if files_scanned > 2000 {
            summary.push(("unit_churn_skipped".into(), Value::Bool(true)));
        }
        push_extractor_warnings(&mut summary);
        Value::object(summary)
    }

    pub fn update(&mut self) -> Result<Value, String> {
        if !self.shards.is_empty() && self.only_files.is_none() {
            return self.update_all_shards();
        }
        extract::clear_extractor_warnings();
        if self.active_job.is_some() {
            if let Some(ms) = std::env::var("CHISEL_JOB_PACE_MS")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
            {
                thread::sleep(Duration::from_millis(ms));
            }
        }
        let git = self.git.fork();
        // The file list and the new commits are independent git calls; run them together. The
        // commits are `analysed..HEAD` (none when HEAD has not moved); a snapshot without a
        // recorded head, or one whose commit git no longer has, reads by date instead.
        let since = store::meta_get(&self.store.doc, "last_commit_date");
        let analysed = store::meta_get(&self.store.doc, "analyzed_head").filter(|h| !h.is_empty());
        let head = self.head_now();
        let (files, logged) = thread::scope(|s| {
            let log = s.spawn(|| match (&analysed, &head) {
                (Some(a), Some(h)) if a == h => Vec::new(),
                (Some(a), Some(h)) => git
                    .parse_log_range(&format!("{a}..{h}"))
                    .or_else(|_| git.parse_log_since(since.as_deref()))
                    .unwrap_or_default(),
                _ => git.parse_log_since(since.as_deref()).unwrap_or_default(),
            });
            (self.scan_code_files(&git), log.join().unwrap_or_default())
        });
        // The whole map now follows this HEAD; an update of one folder or file list does not.
        let new_head = head
            .filter(|h| analysed.as_deref() != Some(h.as_str()))
            .filter(|_| self.directory.is_none() && self.only_files.is_none());
        if let Some(h) = &new_head {
            store::meta_set(&mut self.store.doc, "analyzed_head", h);
            store::meta_set(&mut self.store.doc, "analyzed_at", &now_iso_utc());
        }
        let mut before: HashMap<String, (String, i64, i64, f64)> = HashMap::new();
        for row in self.store.rows("file_hashes") {
            let Some(path) = row.get("file_path").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(hash) = row.get("hash").and_then(|v| v.as_str()) else {
                continue;
            };
            let mtime_ns = row.get("mtime_ns").and_then(|v| v.as_i64()).unwrap_or(0);
            let size = row.get("size").and_then(|v| v.as_i64()).unwrap_or(-1);
            let mtime = row.get("mtime").and_then(|v| v.as_f64()).unwrap_or(-1.0);
            before.insert(path.to_string(), (hash.to_string(), mtime_ns, size, mtime));
        }
        let mut changed: Vec<String> = Vec::new();
        // Same content, new mtime (a checkout, a worktree): remembered so the next check is a stat.
        let mut restamp: HashMap<String, HashedFile> = HashMap::new();
        for rel in &files {
            let abs = self.project_dir.join(rel);
            if let Some((hash, mtime_ns, size, mtime)) = before.get(rel) {
                if disk_unchanged(&abs, *mtime_ns, *size, *mtime) {
                    continue;
                }
                // An overlay's fresh copy: git says this file is main's indexed one; only stat it.
                if self.known_same.contains(rel) {
                    if let Some(mut stamped) = HashedFile::from_stat(&abs) {
                        stamped.hash = hash.clone();
                        restamp.insert(rel.clone(), stamped);
                        continue;
                    }
                }
            }
            let content = fs::read(&abs).unwrap_or_default();
            let hash = sha256_hex(&content);
            if before.get(rel).map(|(h, _, _, _)| h.as_str()) != Some(hash.as_str()) {
                // An overlay: a fresh checkout can hold main's indexed file with other line endings.
                match before
                    .get(rel)
                    .filter(|(h, _, _, _)| self.same_as_base_but_line_endings(rel, h, &content))
                {
                    Some((h, _, _, _)) => {
                        let mut stamped = HashedFile::from_path(&abs, &content);
                        stamped.hash = h.clone();
                        restamp.insert(rel.clone(), stamped);
                    }
                    None => changed.push(rel.clone()),
                }
            } else if self.restamp_unchanged {
                restamp.insert(rel.clone(), HashedFile::from_path(&abs, &content));
            }
        }
        if !restamp.is_empty() {
            let rows: Vec<Value> = self
                .store
                .array("file_hashes")
                .into_iter()
                .map(|row| {
                    match row
                        .get("file_path")
                        .and_then(|v| v.as_str())
                        .and_then(|p| restamp.get(p).map(|h| (p.to_string(), h)))
                    {
                        Some((p, h)) => h.row(&p),
                        None => row,
                    }
                })
                .collect();
            self.store.doc.insert("file_hashes", Value::Array(rows));
        }
        let file_set: HashSet<&str> = files.iter().map(|s| s.as_str()).collect();
        let removed: Vec<String> = before
            .keys()
            .filter(|path| !file_set.contains(path.as_str()))
            .cloned()
            .collect();
        let known: BTreeSet<String> = self
            .store
            .rows("commits")
            .iter()
            .filter_map(|c| {
                c.get("hash")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            })
            .collect();
        let new_commits: Vec<git::Commit> = logged
            .into_iter()
            .filter(|c| !known.contains(&c.hash))
            .collect();
        let commit_touch: BTreeSet<String> = new_commits
            .iter()
            .flat_map(|c| c.files.iter().map(|f| f.path.clone()))
            .collect();
        if changed.is_empty() && new_commits.is_empty() && removed.is_empty() {
            let cleaned = self.cleanup_orphaned_results();
            if cleaned > 0 || !restamp.is_empty() || new_head.is_some() {
                self.store.save()?;
            }
            return Ok(Value::object(vec![
                ("files_updated".into(), Value::Int(0)),
                ("code_units_found".into(), Value::Int(0)),
                ("new_commits".into(), Value::Int(0)),
                ("edge_rebuild_skipped".into(), Value::Bool(true)),
                ("orphaned_results_cleaned".into(), Value::Int(cleaned)),
                (
                    "active_file_locks".into(),
                    Value::Int(self.active_locks().len() as i64),
                ),
            ]));
        }
        if let Some(src) = &self.source_base {
            self.source_base = Some(src.without(&changed));
        }
        // Changed files and new commits only. Untouched files keep their units, blame, and edges.
        let summary = self.analyze_subset(
            &git,
            &files,
            &changed,
            &new_commits,
            &commit_touch,
            &removed,
        )?;
        Ok(summary)
    }

    /// For an overlay: `content` is main's file as indexed (`base_hash`), apart from carriage returns.
    fn same_as_base_but_line_endings(&self, rel: &str, base_hash: &str, content: &[u8]) -> bool {
        let Some(base) = &self.overlay_base else {
            return false;
        };
        let Ok(main) = fs::read(base.join(rel)) else {
            return false;
        };
        if sha256_hex(&main) != base_hash {
            return false;
        }
        let strip = |b: &[u8]| b.iter().copied().filter(|c| *c != 13).collect::<Vec<u8>>();
        strip(&main) == strip(content)
    }

    pub(super) fn analyze_subset(
        &mut self,
        git: &GitAnalyzer,
        files: &[String],
        changed: &[String],
        new_commits: &[git::Commit],
        _commit_touch: &BTreeSet<String>,
        removed: &[String],
    ) -> Result<Value, String> {
        let changed_set: BTreeSet<&str> = changed.iter().map(|s| s.as_str()).collect();
        let mut units: Vec<Value> = self
            .store
            .array("code_units")
            .into_iter()
            .filter(|u| {
                u.get("file_path")
                    .and_then(|v| v.as_str())
                    .is_none_or(|p| !changed_set.contains(p))
            })
            .collect();
        let mut units_by_file: BTreeMap<String, Vec<CodeUnit>> = BTreeMap::new();
        for rel in changed {
            let abs = self.project_dir.join(rel);
            let content = fs::read(&abs).unwrap_or_default();
            let text = String::from_utf8_lossy(&content);
            let extracted = extract::extract_code_units_in(
                rel,
                &text,
                Some(&self.project_dir),
                self.allow_repo_extractor,
            );
            let hash = sha256_hex(&content);
            for u in &extracted {
                units.push(unit_obj(rel, u, &hash));
            }
            units_by_file.insert(rel.clone(), extracted);
        }
        self.store.doc.insert("code_units", Value::Array(units));

        if !new_commits.is_empty() {
            let mut commit_rows = self.store.array("commits");
            let mut file_rows = self.store.array("commit_files");
            for c in new_commits {
                if commit_rows
                    .iter()
                    .any(|row| row.get("hash").and_then(|v| v.as_str()) == Some(c.hash.as_str()))
                {
                    continue;
                }
                commit_rows.push(Value::object(vec![
                    ("hash".into(), Value::String(c.hash.clone())),
                    ("author".into(), Value::String(c.author.clone())),
                    ("author_email".into(), Value::String(c.author_email.clone())),
                    ("date".into(), Value::String(c.date.clone())),
                    ("message".into(), Value::String(c.message.clone())),
                ]));
                for f in &c.files {
                    file_rows.push(Value::object(vec![
                        ("hash".into(), Value::String(c.hash.clone())),
                        ("path".into(), Value::String(f.path.clone())),
                        ("insertions".into(), Value::Int(f.insertions)),
                        ("deletions".into(), Value::Int(f.deletions)),
                        ("date".into(), Value::String(c.date.clone())),
                        ("author".into(), Value::String(c.author.clone())),
                    ]));
                }
            }
            self.store.doc.insert("commits", Value::Array(commit_rows));
            self.store
                .doc
                .insert("commit_files", Value::Array(file_rows));
            if let Some(latest) = new_commits.iter().map(|c| c.date.as_str()).max() {
                store::meta_set(&mut self.store.doc, "last_commit_date", latest);
            }
            let all_commits = commits_from_store(&self.store.doc);
            let authors = all_commits
                .iter()
                .map(|c| c.author.as_str())
                .collect::<BTreeSet<_>>()
                .len();
            let mut adaptive = impact::coupling_threshold(all_commits.len() as i64);
            if authors <= 1 {
                adaptive = (adaptive / 2).max(1);
            }
            store::meta_set(
                &mut self.store.doc,
                "co_change_query_min",
                &adaptive.to_string(),
            );
            store::meta_set(
                &mut self.store.doc,
                "distinct_authors",
                &authors.to_string(),
            );
            self.store.doc.insert(
                "co_changes",
                Value::Array(co_changes_of(&all_commits, adaptive)),
            );
        }

        let skip_unit = files.len() > 2000;
        let mut unit_tasks: Vec<history_churn::Task> = Vec::new();
        let mut scope = changed.to_vec();
        for path in _commit_touch {
            if files.iter().any(|f| f == path) && !scope.iter().any(|f| f == path) {
                scope.push(path.clone());
            }
        }
        let scope_set: std::collections::HashSet<&str> = scope.iter().map(|s| s.as_str()).collect();
        let mut churn_rows: Vec<Value> = self
            .store
            .array("churn")
            .into_iter()
            .filter(|row| {
                let file = row.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
                !scope_set.contains(file)
            })
            .collect();
        let now = impact::now_unix();
        let commit_files = self.store.array("commit_files");
        let mut commit_files_by_path: HashMap<&str, Vec<&Value>> = HashMap::new();
        for row in &commit_files {
            if let Some(p) = row.get("path").and_then(|v| v.as_str()) {
                if scope_set.contains(p) {
                    commit_files_by_path.entry(p).or_default().push(row);
                }
            }
        }
        for rel in &scope {
            let mut dates = Vec::new();
            let mut ins = 0i64;
            let mut del = 0i64;
            let mut authors = BTreeSet::new();
            let mut last = String::new();
            let mut count = 0i64;
            if let Some(rows) = commit_files_by_path.get(rel.as_str()) {
                for row in rows {
                    let date = row.get("date").and_then(|v| v.as_str()).unwrap_or("");
                    if impact::parse_iso_unix(date).is_some() {
                        count += 1;
                        dates.push(date.to_string());
                        if let Some(a) = row.get("author").and_then(|v| v.as_str()) {
                            authors.insert(a.to_string());
                        }
                        ins += row.get("insertions").and_then(|v| v.as_i64()).unwrap_or(0);
                        del += row.get("deletions").and_then(|v| v.as_i64()).unwrap_or(0);
                        if last.is_empty() || date > last.as_str() {
                            last = date.to_string();
                        }
                    }
                }
            }
            let score = impact::churn_score(&dates, now);
            churn_rows.push(churn_row(
                rel,
                "",
                ChurnCounts {
                    commits: count,
                    authors: authors.len() as i64,
                    insertions: ins,
                    deletions: del,
                },
                &last,
                score,
            ));
        }
        if !skip_unit {
            let stored_units = self.store.array("code_units");
            let mut units_needed: HashMap<&str, Vec<CodeUnit>> = HashMap::new();
            for u in &stored_units {
                if let Some(fp) = u.get("file_path").and_then(|v| v.as_str()) {
                    if scope_set.contains(fp) && !units_by_file.contains_key(fp) {
                        units_needed
                            .entry(fp)
                            .or_default()
                            .push(code_unit_from_row(u));
                    }
                }
            }
            for rel in &scope {
                if units_by_file.contains_key(rel) {
                    continue;
                }
                units_by_file.insert(
                    rel.clone(),
                    units_needed.remove(rel.as_str()).unwrap_or_default(),
                );
            }
            unit_tasks = unit_log_tasks(&scope, &units_by_file);
        }
        let renames = rename_targets(
            commit_files
                .iter()
                .filter_map(|r| Some((r.get("hash")?.as_str()?, r.get("path")?.as_str()?))),
        );
        // The history of the changed files (git) runs while the edges are rebuilt (CPU).
        let history_dir = self.project_dir.clone();
        let history_stream = self.history_stream;
        let (changed_sources, edge_rebuild_skipped) = std::thread::scope(|sc| {
            let pending = sc.spawn(|| {
                history_churn::churn_and_blame(
                    git,
                    &history_dir,
                    &scope,
                    &unit_tasks,
                    &renames,
                    history_stream,
                    false,
                )
            });
            let changed_tests: Vec<String> = changed
                .iter()
                .filter(|p| looks_like_test(p))
                .cloned()
                .collect();
            let changed_sources: Vec<String> = changed
                .iter()
                .filter(|p| !looks_like_test(p))
                .cloned()
                .collect();
            let mut tests_to_rebuild = changed_tests.clone();
            let mut tests_to_rebuild_set: std::collections::HashSet<String> =
                tests_to_rebuild.iter().cloned().collect();
            let prior_tests = self.store.array("test_units");
            let prior_test_files: std::collections::HashSet<&str> = prior_tests
                .iter()
                .filter_map(|u| u.get("file_path").and_then(|v| v.as_str()))
                .collect();
            for path in &changed_sources {
                let fresh = units_by_file
                    .get(path)
                    .is_some_and(|units| units.iter().any(|u| is_test_unit_type(&u.unit_type)));
                if (fresh || prior_test_files.contains(path.as_str()))
                    && tests_to_rebuild_set.insert(path.clone())
                {
                    tests_to_rebuild.push(path.clone());
                }
            }
            let changed_sources_set: std::collections::HashSet<&str> =
                changed_sources.iter().map(|s| s.as_str()).collect();
            let removed_set: std::collections::HashSet<&str> =
                removed.iter().map(|s| s.as_str()).collect();
            if !changed_sources.is_empty() || !removed.is_empty() {
                let test_file_by_id: HashMap<&str, &str> = prior_tests
                    .iter()
                    .filter_map(|unit| {
                        Some((unit.get("id")?.as_str()?, unit.get("file_path")?.as_str()?))
                    })
                    .collect();
                for edge in self.store.rows("test_edges") {
                    let code_id = edge.get("code_id").and_then(|v| v.as_str()).unwrap_or("");
                    let code_file = edge.get("code_file").and_then(|v| v.as_str()).unwrap_or("");
                    let code_prefix = code_id.split_once(':').map(|(f, _)| f).unwrap_or("");
                    let targets_changed = changed_sources_set.contains(code_prefix);
                    let targets_removed =
                        removed_set.contains(code_file) || removed_set.contains(code_prefix);
                    if !targets_changed && !targets_removed {
                        continue;
                    }
                    let tid = edge.get("test_id").and_then(|v| v.as_str()).unwrap_or("");
                    let Some(&test_file) = test_file_by_id.get(tid) else {
                        continue;
                    };
                    if removed_set.contains(test_file) {
                        continue;
                    }
                    if tests_to_rebuild_set.insert(test_file.to_string()) {
                        tests_to_rebuild.push(test_file.to_string());
                    }
                }
            }
            let edge_rebuild_skipped = tests_to_rebuild.is_empty();
            if edge_rebuild_skipped {
                // No test content changed and no edge still names a replaced code id.
            } else {
                for rel in &tests_to_rebuild {
                    if !units_by_file.contains_key(rel) {
                        let content =
                            fs::read_to_string(self.sources().path(rel)).unwrap_or_default();
                        self.source_reads += 1;
                        units_by_file.insert(
                            rel.clone(),
                            extract::extract_code_units_in(
                                rel,
                                &content,
                                Some(&self.project_dir),
                                self.allow_repo_extractor,
                            ),
                        );
                    }
                }
                let (fresh_units, fresh_edges, fresh_static) =
                    self.build_tests_and_edges(&tests_to_rebuild, &units_by_file);
                let mut test_units: Vec<Value> = self
                    .store
                    .array("test_units")
                    .into_iter()
                    .filter(|u| {
                        u.get("file_path")
                            .and_then(|v| v.as_str())
                            .is_none_or(|p| !tests_to_rebuild_set.contains(p))
                    })
                    .collect();
                test_units.extend(fresh_units);
                let mut edges: Vec<Value> = self
                    .store
                    .array("test_edges")
                    .into_iter()
                    .filter(|e| {
                        let tid = e.get("test_id").and_then(|v| v.as_str()).unwrap_or("");
                        let code_id = e.get("code_id").and_then(|v| v.as_str()).unwrap_or("");
                        let test_prefix = tid.split_once(':').map(|(f, _)| f).unwrap_or("");
                        let code_prefix = code_id.split_once(':').map(|(f, _)| f).unwrap_or("");
                        !tests_to_rebuild_set.contains(test_prefix)
                            && !changed_sources_set.contains(code_prefix)
                    })
                    .collect();
                edges.extend(fresh_edges);
                let mut static_rows: Vec<Value> = self
                    .store
                    .array("static_test_imports")
                    .into_iter()
                    .filter(|r| {
                        r.get("test_file")
                            .and_then(|v| v.as_str())
                            .is_none_or(|p| !tests_to_rebuild_set.contains(p))
                    })
                    .collect();
                static_rows.extend(fresh_static);
                self.store
                    .doc
                    .insert("test_units", Value::Array(test_units));
                self.store.doc.insert("test_edges", Value::Array(edges));
                self.store
                    .doc
                    .insert("static_test_imports", Value::Array(static_rows));
            }
            let history = pending.join().unwrap_or_else(|_| {
                history_churn::churn_and_blame(
                    git,
                    &history_dir,
                    &scope,
                    &unit_tasks,
                    &renames,
                    history_stream,
                    false,
                )
            });
            for (task, func_commits) in unit_tasks.iter().zip(history.logs) {
                let Some(func_commits) = func_commits else {
                    continue;
                };
                if func_commits.is_empty() {
                    continue;
                }
                let (func_count, author_n, ins, del, last, func_score) =
                    unit_churn_from(&func_commits, &task.0);
                churn_rows.push(churn_row(
                    &task.0,
                    &task.1,
                    ChurnCounts {
                        commits: func_count,
                        authors: author_n,
                        insertions: ins,
                        deletions: del,
                    },
                    &last,
                    func_score,
                ));
            }
            self.store.doc.insert("churn", Value::Array(churn_rows));

            let mut blame_rows: Vec<Value> = self
                .store
                .array("blame")
                .into_iter()
                .filter(|row| {
                    row.get("file_path")
                        .and_then(|v| v.as_str())
                        .is_none_or(|p| !scope_set.contains(p))
                })
                .collect();
            let mut hash_rows: Vec<Value> = self
                .store
                .array("file_hashes")
                .into_iter()
                .filter(|row| {
                    row.get("file_path")
                        .and_then(|v| v.as_str())
                        .is_none_or(|p| !scope_set.contains(p))
                })
                .collect();
            let mut scope_hashes: HashMap<&str, String> = HashMap::with_capacity(scope.len());
            for rel in &scope {
                let abs = self.project_dir.join(rel);
                let content = fs::read(&abs).unwrap_or_default();
                let hashed = HashedFile::from_path(&abs, &content);
                scope_hashes.insert(rel.as_str(), hashed.hash.clone());
                hash_rows.push(hashed.row(rel));
            }
            for (rel, blocks) in scope.iter().zip(history.blames) {
                let hash = scope_hashes
                    .get(rel.as_str())
                    .map(String::as_str)
                    .unwrap_or("");
                for b in blocks {
                    blame_rows.push(Value::object(vec![
                        ("file_path".into(), Value::String(rel.clone())),
                        ("content_hash".into(), Value::String(hash.into())),
                        ("line_start".into(), Value::Int(b.line_start as i64)),
                        ("line_end".into(), Value::Int(b.line_end as i64)),
                        ("author".into(), Value::String(b.author)),
                        ("author_email".into(), Value::String(b.author_email)),
                        ("commit_hash".into(), Value::String(b.commit_hash)),
                    ]));
                }
            }
            self.store.doc.insert("blame", Value::Array(blame_rows));
            self.store
                .doc
                .insert("file_hashes", Value::Array(hash_rows));
            fill_branch_co_changes(git, &mut self.store.doc);

            (changed_sources, edge_rebuild_skipped)
        });
        let mut imports: Vec<Value> = self
            .store
            .array("import_edges")
            .into_iter()
            .filter(|e| {
                e.get("importer_file")
                    .and_then(|v| v.as_str())
                    .is_none_or(|p| !changed_set.contains(p))
            })
            .collect();
        imports.extend(self.build_import_edges(&changed_sources));
        self.store.doc.insert("import_edges", Value::Array(imports));
        self.drop_removed_paths(removed);
        self.store.save()?;
        let cleaned = self.cleanup_orphaned_results();
        let found = changed
            .iter()
            .map(|rel| units_by_file.get(rel).map(|u| u.len() as i64).unwrap_or(0))
            .sum::<i64>();
        let mut summary = vec![
            (
                "files_updated".into(),
                Value::Int((changed.len() + removed.len()) as i64),
            ),
            ("code_units_found".into(), Value::Int(found)),
            ("new_commits".into(), Value::Int(new_commits.len() as i64)),
            (
                "edge_rebuild_skipped".into(),
                Value::Bool(edge_rebuild_skipped),
            ),
            ("orphaned_results_cleaned".into(), Value::Int(cleaned)),
            (
                "active_file_locks".into(),
                Value::Int(self.active_locks().len() as i64),
            ),
        ];
        if skip_unit {
            summary.push(("unit_churn_skipped".into(), Value::Bool(true)));
        }
        push_extractor_warnings(&mut summary);
        Ok(Value::object(summary))
    }

    fn drop_removed_paths(&mut self, removed: &[String]) {
        if removed.is_empty() {
            return;
        }
        let gone = |path: &str| removed.iter().any(|p| p == path);
        let id_gone = |id: &str| {
            removed
                .iter()
                .any(|path| id.starts_with(&format!("{path}:")))
        };
        let keep_units = |rows: Vec<Value>| -> Vec<Value> {
            rows.into_iter()
                .filter(|row| {
                    row.get("file_path")
                        .and_then(|v| v.as_str())
                        .is_none_or(|p| !gone(p))
                })
                .collect()
        };
        self.store.doc.insert(
            "code_units",
            Value::Array(keep_units(self.store.array("code_units"))),
        );
        self.store.doc.insert(
            "test_units",
            Value::Array(keep_units(self.store.array("test_units"))),
        );
        self.store
            .doc
            .insert("churn", Value::Array(keep_units(self.store.array("churn"))));
        self.store
            .doc
            .insert("blame", Value::Array(keep_units(self.store.array("blame"))));
        self.store.doc.insert(
            "file_hashes",
            Value::Array(keep_units(self.store.array("file_hashes"))),
        );
        let edges: Vec<Value> = self
            .store
            .array("test_edges")
            .into_iter()
            .filter(|edge| {
                let tid = edge.get("test_id").and_then(|v| v.as_str()).unwrap_or("");
                let code_id = edge.get("code_id").and_then(|v| v.as_str()).unwrap_or("");
                let code_file = edge.get("code_file").and_then(|v| v.as_str()).unwrap_or("");
                !id_gone(tid) && !id_gone(code_id) && !gone(code_file)
            })
            .collect();
        self.store.doc.insert("test_edges", Value::Array(edges));
        let static_rows: Vec<Value> = self
            .store
            .array("static_test_imports")
            .into_iter()
            .filter(|row| {
                row.get("test_file")
                    .and_then(|v| v.as_str())
                    .is_none_or(|p| !gone(p))
                    && row
                        .get("code_file")
                        .and_then(|v| v.as_str())
                        .is_none_or(|p| !gone(p))
            })
            .collect();
        self.store
            .doc
            .insert("static_test_imports", Value::Array(static_rows));
        let imports: Vec<Value> = self
            .store
            .array("import_edges")
            .into_iter()
            .filter(|row| {
                row.get("importer_file")
                    .and_then(|v| v.as_str())
                    .is_none_or(|p| !gone(p))
                    && row
                        .get("imported_file")
                        .and_then(|v| v.as_str())
                        .is_none_or(|p| !gone(p))
            })
            .collect();
        self.store.doc.insert("import_edges", Value::Array(imports));
    }

    pub(super) fn scan_code_files(&self, git: &GitAnalyzer) -> Vec<String> {
        let mut files = if self.include_ignored {
            walk_code(&self.project_dir, true)
        } else {
            git.ls_code_candidates()
                .unwrap_or_else(|_| walk_code(&self.project_dir, false))
        };
        files.retain(|p| extract::path_has_code_extension(p) && !p.contains(".chisel/"));
        files = crate::corpus_guard::filter_contained_rel_paths(&self.project_dir, files);
        if let Some(only) = &self.only_files {
            files.retain(|p| only.contains(p));
        }
        if let Some(dir) = &self.directory {
            let prefix = format!("{dir}/");
            files.retain(|p| p == dir || p.starts_with(&prefix));
        }
        files.sort();
        files.dedup();
        files
    }

    pub(super) fn test_file_set(&self) -> BTreeSet<String> {
        self.store
            .array("test_units")
            .into_iter()
            .filter_map(|u| {
                u.get("file_path")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            })
            .collect()
    }

    pub(super) fn build_tests_and_edges(
        &mut self,
        files: &[String],
        units_by_file: &BTreeMap<String, Vec<CodeUnit>>,
    ) -> (Vec<Value>, Vec<Value>, Vec<Value>) {
        let mut test_units = Vec::new();
        // Cargo package folders: a detected read scope that holds two or more is not kept.
        let package_dirs: BTreeSet<String> = {
            let mut crates = crate::cargo::Crates::new(&self.project_dir);
            let mut dirs: BTreeSet<String> = BTreeSet::new();
            let mut seen: BTreeSet<String> = BTreeSet::new();
            for u in self.store.array("code_units") {
                let Some(f) = u.get("file_path").and_then(|v| v.as_str()) else {
                    continue;
                };
                let dir = f.rsplit_once('/').map(|(d, _)| d).unwrap_or("").to_string();
                if seen.insert(dir) {
                    if let Some(c) = crates.crate_of(f) {
                        dirs.insert(c);
                    }
                }
            }
            dirs
        };
        for rel in files {
            let units = units_by_file.get(rel).cloned().unwrap_or_default();
            let abs = self.sources().path(rel);
            let content = fs::read_to_string(&abs).unwrap_or_default();
            self.source_reads += 1;
            let framework = extract::framework_for(rel, &content)
                .unwrap_or(if looks_like_test(rel) { "test" } else { "" });
            let annotated = extract::annotated_names(&content, framework);
            let as_file = looks_like_test(rel) || framework == "gtest";
            let selected: Vec<CodeUnit> = units
                .into_iter()
                .filter(|u| {
                    if is_test_unit_type(&u.unit_type) {
                        return as_file
                            || framework == "rust"
                            || framework == "gtest"
                            || framework == "jest"
                            || framework == "playwright";
                    }
                    if !as_file {
                        return false;
                    }
                    let bare = u.name.rsplit('.').next().unwrap_or(&u.name);
                    annotated.contains(bare)
                        || annotated.contains(&u.name)
                        || extract::is_test_name(&u.name, framework)
                })
                .collect();
            if !as_file && selected.is_empty() {
                continue;
            }
            let hash = sha256_hex(content.as_bytes());
            if selected.is_empty() {
                if matches!(
                    framework,
                    "junit"
                        | "csharp_test"
                        | "xctest"
                        | "gtest"
                        | "pytest"
                        | "go"
                        | "jest"
                        | "playwright"
                ) {
                    continue;
                }
                let stem = rel.rsplit(['/', '\\']).next().unwrap_or(rel);
                test_units.push(Value::object(vec![
                    ("id".into(), Value::String(format!("{rel}:{stem}"))),
                    ("file_path".into(), Value::String(rel.clone())),
                    ("name".into(), Value::String(stem.into())),
                    ("framework".into(), Value::String(framework.into())),
                    ("line_start".into(), Value::Int(1)),
                    ("line_end".into(), Value::Int(1)),
                    ("content_hash".into(), Value::String(hash)),
                ]));
                continue;
            }
            // Paths a Rust test reads by a path it writes down (a guard over `src/`): a change
            // there names the test, whatever the call graph says. A test file is read whole (its
            // helpers do the reading); an inline test by its own lines and helpers.
            let file_reads = if rel.ends_with(".rs") && as_file {
                super::selection::detected_scopes(&content, rel, &package_dirs)
            } else {
                Vec::new()
            };
            let all_units = units_by_file.get(rel).map(|u| u.as_slice()).unwrap_or(&[]);
            for u in selected {
                let mut row = Value::object(vec![
                    ("id".into(), Value::String(format!("{rel}:{}", u.name))),
                    ("file_path".into(), Value::String(rel.clone())),
                    ("name".into(), Value::String(u.name.clone())),
                    ("framework".into(), Value::String(framework.into())),
                    ("line_start".into(), Value::Int(u.line_start as i64)),
                    ("line_end".into(), Value::Int(u.line_end as i64)),
                    ("content_hash".into(), Value::String(hash.clone())),
                ]);
                let reads = if !rel.ends_with(".rs") {
                    Vec::new()
                } else if as_file {
                    file_reads.clone()
                } else {
                    super::selection::detected_scopes(
                        &test_body_with_helpers(&content, &row, all_units),
                        rel,
                        &package_dirs,
                    )
                };
                if !reads.is_empty() {
                    row.insert(
                        "reads",
                        Value::Array(reads.into_iter().map(Value::String).collect()),
                    );
                }
                test_units.push(row);
            }
        }
        let code_units = self.store.array("code_units");
        let mut edges = Vec::new();
        let mut static_rows = Vec::new();
        let mut static_seen = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let shared_index = bare_name_index(&code_units);
        if !test_units.is_empty() {
            self.bare_index_builds += 1;
        }
        let import_index = ImportPathIndex::from_units(&code_units);
        let mut id_file: HashMap<&str, &str> = HashMap::new();
        for unit in &code_units {
            if let (Some(id), Some(path)) = (
                unit.get("id").and_then(|v| v.as_str()),
                unit.get("file_path").and_then(|v| v.as_str()),
            ) {
                id_file.insert(id, path);
            }
        }
        let test_ids: BTreeSet<&str> = test_units
            .iter()
            .filter_map(|t| t.get("id").and_then(|v| v.as_str()))
            .collect();
        let type_files = type_files(&code_units);
        let mut use_cache: HashMap<String, HashMap<String, Vec<Vec<String>>>> = HashMap::new();
        let mut declared_cache: HashMap<String, BTreeSet<String>> = HashMap::new();
        let sources = self.sources();
        // A Rust test only reaches its own crate and the crates it depends on.
        let mut crates = crate::cargo::Crates::new(&self.project_dir);
        let mut dep_cache: BTreeMap<String, (String, Vec<extract::Dep>, BTreeSet<String>)> =
            BTreeMap::new();
        // Rust calls resolve by type and path (`resolve.rs`); C and C++ keep the file narrowing.
        let mut resolver =
            super::resolve::RustResolver::new(self.sources(), &code_units, type_files.clone());
        for tu in &test_units {
            let file = tu.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
            let tid = tu.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let index = &shared_index;
            if !dep_cache.contains_key(file) {
                let content = fs::read_to_string(sources.path(file)).unwrap_or_default();
                let deps = extract::extract_deps_in(
                    file,
                    &content,
                    Some(&self.project_dir),
                    self.allow_repo_extractor,
                );
                let resolved = resolve_deps(&deps, &import_index);
                dep_cache.insert(file.to_string(), (content, deps, resolved));
            }
            let (content, file_deps, resolved) = dep_cache.get(file).expect("deps");
            // A Rust `#[test]` reads its calls from its own lines plus the same-file helpers it
            // calls, not from every test in the file. Inside a code file it tests that file,
            // so it may link to it.
            let rust_test = tu.get("framework").and_then(|v| v.as_str()) == Some("rust");
            let inline = rust_test && !looks_like_test(file);
            let body_deps;
            let body_text;
            let (deps, call_text): (&Vec<extract::Dep>, &str) = if rust_test {
                body_text = test_body_with_helpers(
                    content,
                    tu,
                    units_by_file.get(file).map(|u| u.as_slice()).unwrap_or(&[]),
                );
                body_deps = extract::extract_deps_in(
                    file,
                    &body_text,
                    Some(&self.project_dir),
                    self.allow_repo_extractor,
                );
                (&body_deps, &body_text)
            } else {
                (file_deps, content.as_str())
            };
            // Names called in many files (new, len, parse) are narrowed by how they are called.
            let narrowing = matches!(extract::detect_language(file), Some("rust" | "c" | "cpp"))
                .then(|| {
                    let uses = use_cache
                        .entry(file.to_string())
                        .or_insert_with(|| extract::calls::use_paths(content));
                    (extract::calls::call_sites_scoped(call_text), uses.clone())
                });
            let is_rust = extract::detect_language(file) == Some("rust");
            let rust_scope = narrowing.as_ref().filter(|_| is_rust).map(|(_, uses)| {
                let line = tu
                    .get("line_start")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0)
                    .max(0) as usize;
                (
                    extract::rust_items::local_types(call_text),
                    super::resolve::type_idents(call_text, uses),
                    resolver.self_type_at(file, line),
                )
            });
            for path in resolved {
                let key = format!("{file}|{path}");
                if static_seen.insert(key) {
                    static_rows.push(Value::object(vec![
                        ("test_file".into(), Value::String(file.into())),
                        ("code_file".into(), Value::String(path.clone())),
                    ]));
                }
            }
            for dep in deps {
                let mut matched: Vec<(String, f64, String)> =
                    match_dep(file, dep, &code_units, resolved, index)
                        .into_iter()
                        .map(|c| (c, 1.0, String::new()))
                        .collect();
                if let (Some((sites, uses)), true) = (&narrowing, dep.module_path.is_none()) {
                    let ids: Vec<String> = matched.drain(..).map(|m| m.0).collect();
                    if let Some((locals, idents, self_type)) = &rust_scope {
                        let ctx = super::resolve::Ctx {
                            file,
                            uses,
                            locals,
                            self_type: self_type.as_deref(),
                            idents,
                        };
                        matched = resolver
                            .resolve(&ctx, &dep.name, sites.get(&dep.name), &ids, &id_file)
                            .into_iter()
                            .map(|r| (r.id, r.conf, r.owner))
                            .collect();
                    } else {
                        let mut declares = |f: &str, ty: &str| {
                            declared_cache
                                .entry(f.to_string())
                                .or_insert_with(|| {
                                    declared_types(
                                        &fs::read_to_string(sources.path(f)).unwrap_or_default(),
                                    )
                                })
                                .contains(ty)
                        };
                        matched = narrow_by_call_site(
                            file,
                            &dep.name,
                            ids,
                            sites.get(&dep.name),
                            uses,
                            &id_file,
                            &type_files,
                            &mut declares,
                        )
                        .into_iter()
                        .map(|c| (c, 1.0, String::new()))
                        .collect();
                    }
                }
                for (cid, conf, owner) in matched {
                    let code_file = id_file.get(cid.as_str()).copied().unwrap_or("");
                    if code_file.is_empty()
                        || (code_file == file && !inline)
                        || !crates.allows(file, code_file)
                    {
                        continue;
                    }
                    if inline
                        && cid
                            .rsplit_once(':')
                            .is_some_and(|(unit, _)| test_ids.contains(unit))
                    {
                        continue;
                    }
                    let key = format!("{tid}|{cid}|{}", dep.dep_type);
                    if !seen.insert(key) {
                        continue;
                    }
                    let weight =
                        extract::proximity_weight(file, code_file) * dep.confidence.sqrt() * conf;
                    edges.push(Value::object(vec![
                        ("test_id".into(), Value::String(tid.into())),
                        ("code_id".into(), Value::String(cid)),
                        ("edge_type".into(), Value::String(dep.dep_type.clone())),
                        ("weight".into(), Value::Float(weight)),
                        ("owner".into(), Value::String(owner)),
                    ]));
                }
            }
        }
        backfill_heuristic(&test_units, &mut edges, &code_units, &mut crates);
        (test_units, edges, static_rows)
    }

    pub(super) fn build_import_edges(&self, files: &[String]) -> Vec<Value> {
        let code_units = self.store.array("code_units");
        let mut by_name: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (i, cu) in code_units.iter().enumerate() {
            let name = cu.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if !name.is_empty() {
                by_name.entry(name).or_default().push(i);
            }
        }
        let mut edges = Vec::new();
        let mut seen = BTreeSet::new();
        for rel in files {
            if looks_like_test(rel) {
                continue;
            }
            let content = fs::read_to_string(self.project_dir.join(rel)).unwrap_or_default();
            for dep in extract::extract_deps_in(
                rel,
                &content,
                Some(&self.project_dir),
                self.allow_repo_extractor,
            ) {
                if dep.dep_type != "import" && dep.dep_type != "tainted_import" {
                    continue;
                }
                let Some(module) = dep.module_path.as_deref() else {
                    continue;
                };
                let Some(hits) = by_name.get(dep.name.as_str()) else {
                    continue;
                };
                for &i in hits {
                    let cu = &code_units[i];
                    let path = cu.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
                    if extract::matches_import_path(path, module) && path != rel {
                        let key = format!("{rel}|{path}");
                        if seen.insert(key) {
                            edges.push(Value::object(vec![
                                ("importer_file".into(), Value::String(rel.clone())),
                                ("imported_file".into(), Value::String(path.into())),
                                ("confidence".into(), Value::Float(1.0)),
                            ]));
                        }
                    }
                }
            }
        }
        edges
    }

    pub fn delete_code_unit(&mut self, id: &str) -> Result<(), String> {
        let kept: Vec<Value> = self
            .store
            .array("code_units")
            .into_iter()
            .filter(|u| u.get("id").and_then(|v| v.as_str()) != Some(id))
            .collect();
        self.store.doc.insert("code_units", Value::Array(kept));
        self.store.save()?;
        Ok(())
    }

    /// The working tree the tests ran against (`git::worktree_tree`), the snapshot folder left
    /// out. `None` outside git, on an unborn branch, or when git fails.
    pub(crate) fn tested_tree(&self) -> Option<git::WorkTree> {
        let root = self
            .result_root
            .clone()
            .unwrap_or_else(|| self.project_dir.clone());
        let mut exclude = vec![".chisel".to_string()];
        let dir = self.store.dir();
        let rel = dir
            .strip_prefix(&root)
            .ok()
            .map(|p| p.to_path_buf())
            .or_else(|| {
                let (d, p) = (dir.canonicalize().ok()?, root.canonicalize().ok()?);
                d.strip_prefix(p).ok().map(|r| r.to_path_buf())
            });
        if let Some(rel) = rel
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .filter(|r| !r.is_empty() && r != ".chisel")
        {
            exclude.push(rel);
        }
        git::worktree_tree(&root, &exclude)
    }

    pub fn record_result(&mut self, test_id: &str, passed: bool) -> Result<Value, String> {
        self.record_result_with(test_id, passed, None, None, None)
    }

    /// One result. `message` (a failure's own words) and `platform` (default: this OS) are kept
    /// with it. A pass also updates `test_passes` with the commit it passed on and the tree it ran
    /// against (`tree`, `dirty`). A failure after passes says so: `first_failure_after` is how
    /// many passes in a row came before it.
    pub fn record_result_with(
        &mut self,
        test_id: &str,
        passed: bool,
        duration_ms: Option<f64>,
        message: Option<&str>,
        platform: Option<&str>,
    ) -> Result<Value, String> {
        if test_id.contains('\0')
            || message.is_some_and(|m| m.contains('\0'))
            || platform.is_some_and(|p| p.contains('\0'))
        {
            return Err("test_id, message, and platform must not contain NUL bytes".into());
        }
        let stored = normalize_test_id(test_id);
        let now = now_secs();
        let platform = platform
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(|p| p.to_ascii_lowercase())
            .unwrap_or_else(|| std::env::consts::OS.to_string());
        let head = git::head_commit_fast(self.result_root.as_deref().unwrap_or(&self.project_dir))
            .unwrap_or_default();
        // The tree the test ran against, for a failure too: diff_impact then knows which tests
        // have a result on this exact tree.
        let tree = if head.is_empty() {
            None
        } else {
            self.tested_tree()
        };
        let mut streak = 0;
        self.store.edit_and_save(|doc| {
            prune_old_results(doc, now);
            streak = if passed {
                0
            } else {
                passes_in_a_row(doc, test_id)
            };
            append_test_result_full(
                doc,
                test_id,
                passed,
                now,
                duration_ms,
                message,
                Some(&platform),
            );
            if let (Some(t), Some(Value::Array(rows))) =
                (tree.as_ref(), doc.get_mut("test_results"))
            {
                if let Some(last) = rows.last_mut() {
                    last.insert("tree", Value::String(t.tree.clone()));
                }
            }
            if passed && !head.is_empty() {
                note_pass(doc, &stored, &head, now, tree.as_ref());
            }
        })?;
        let mut out = vec![
            ("test_id".into(), Value::String(stored.clone())),
            ("passed".into(), Value::Bool(passed)),
            ("recorded".into(), Value::Bool(true)),
            ("platform".into(), Value::String(platform)),
        ];
        if streak > 0 {
            out.push(("first_failure_after".into(), Value::Int(streak as i64)));
        }
        if let Some(tree) = &tree {
            out.push(("tree".into(), Value::String(tree.tree.clone())));
            out.push(("dirty".into(), Value::Bool(tree.dirty)));
        }
        // A failure opens (or counts on) an issue; a pass closes the test's open issue.
        if let Ok(line) = self.note_issue(&stored, passed, message.unwrap_or("")) {
            out.extend(line);
        }
        out.push(("evidence".into(), Value::String(evidence_pointer(&stored))));
        Ok(Value::object(out))
    }

    /// The issue side of one recorded result, as the capture hook does it for a whole run:
    /// a failure opens an issue (with suspects) or counts on the open one, a pass closes the
    /// test's open issue. Returns the reply fields (`issue`, `issue_status`).
    fn note_issue(
        &mut self,
        test_id: &str,
        passed: bool,
        message: &str,
    ) -> Result<Vec<(crate::json::SharedStr, Value)>, String> {
        let has_open = self.store.rows("issues").iter().any(|i| {
            i.get("test").and_then(|v| v.as_str()) == Some(test_id)
                && i.get("status").and_then(|v| v.as_str()) == Some("open")
        });
        if passed && !has_open {
            return Ok(Vec::new());
        }
        let (file, name) = test_id
            .rsplit_once(':')
            .map(|(f, n)| (Some(f.to_string()), n.to_string()))
            .unwrap_or((None, test_id.to_string()));
        let parsed = crate::test_output::Parsed {
            outcomes: vec![crate::test_output::Outcome {
                file,
                name,
                passed,
                message: if passed {
                    String::new()
                } else if message.trim().is_empty() {
                    "failed (record_result gave no message)".to_string()
                } else {
                    message.to_string()
                },
                id: Some(test_id.to_string()),
                ..Default::default()
            }],
            ..Default::default()
        };
        let summary = self.capture(&parsed, "record_result", false)?;
        let mut out = Vec::new();
        let pick = |lines: &[String]| {
            lines
                .iter()
                .find_map(|l| l.split_whitespace().next().map(|s| s.to_string()))
        };
        if let Some(id) = pick(&summary.new) {
            out.push(("issue".into(), Value::String(id)));
            out.push(("issue_status".into(), Value::String("opened".into())));
        } else if let Some(id) = pick(&summary.reopened) {
            out.push(("issue".into(), Value::String(id)));
            out.push(("issue_status".into(), Value::String("reopened".into())));
        } else if let Some(id) = pick(&summary.fixed) {
            out.push(("issue".into(), Value::String(id)));
            out.push(("issue_status".into(), Value::String("closed".into())));
        } else if !passed {
            let open = self
                .store
                .rows("issues")
                .iter()
                .find(|i| {
                    i.get("test").and_then(|v| v.as_str()) == Some(test_id)
                        && i.get("status").and_then(|v| v.as_str()) == Some("open")
                })
                .and_then(|i| i.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()));
            if let Some(id) = open {
                out.push(("issue".into(), Value::String(id)));
                out.push(("issue_status".into(), Value::String("open".into())));
            }
        }
        Ok(out)
    }

    pub fn record_results_batch(&mut self, rows: &[(String, bool)]) -> Result<Value, String> {
        if rows.iter().any(|(id, _)| id.contains('\0')) {
            return Err("test_id must not contain NUL bytes".into());
        }
        let before = self
            .store
            .doc
            .get("generation")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let now = now_secs();
        let head = if rows.iter().any(|(_, p)| *p) {
            git::head_commit_fast(&self.project_dir).unwrap_or_default()
        } else {
            String::new()
        };
        let tree = if head.is_empty() {
            None
        } else {
            self.tested_tree()
        };
        prune_old_results(&mut self.store.doc, now);
        let mut first_failures: Vec<Value> = Vec::new();
        for (test_id, passed) in rows {
            if !*passed {
                let n = passes_in_a_row(&self.store.doc, test_id);
                if n > 0 {
                    first_failures.push(Value::object(vec![
                        ("test_id".into(), Value::String(normalize_test_id(test_id))),
                        ("after_passes".into(), Value::Int(n as i64)),
                    ]));
                }
            }
            append_test_result(&mut self.store.doc, test_id, *passed, now);
            if *passed && !head.is_empty() {
                note_pass(
                    &mut self.store.doc,
                    &normalize_test_id(test_id),
                    &head,
                    now,
                    tree.as_ref(),
                );
            }
        }
        self.store.save()?;
        let after = self
            .store
            .doc
            .get("generation")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let mut out = vec![
            ("recorded".into(), Value::Int(rows.len() as i64)),
            ("generation_delta".into(), Value::Int(after - before)),
        ];
        if !first_failures.is_empty() {
            out.push(("first_failures".into(), Value::Array(first_failures)));
        }
        Ok(Value::object(out))
    }

    pub(super) fn rebuild_cross_shard(&mut self) -> Result<(), String> {
        let shards = self.shards.clone();
        if shards.is_empty() {
            return Ok(());
        }
        let mut names: Vec<String> = shards.iter().map(|(name, _)| name.clone()).collect();
        if self
            .store
            .dir()
            .join("shards")
            .join(UNASSIGNED_SHARD)
            .join(store::STORE_NAME)
            .exists()
        {
            names.push(UNASSIGNED_SHARD.to_string());
        }
        let mut all_units: Vec<Value> = Vec::new();
        let mut local_edges: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        let mut local_units: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        let mut test_files: Vec<(String, String, String)> = Vec::new();
        for name in &names {
            let sub = self.open_shard(name)?;
            let units = sub.store.array("code_units");
            all_units.extend(units.iter().cloned());
            local_units.insert(name.clone(), units);
            local_edges.insert(name.clone(), sub.store.array("test_edges"));
            for unit in sub.store.array("test_units") {
                let file = unit
                    .get("file_path")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let id = unit
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let test_name = unit
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if file.is_empty() || id.is_empty() {
                    continue;
                }
                test_files.push((name.clone(), file, format!("{id}\t{test_name}")));
            }
        }
        let index = bare_name_index(&all_units);
        let mut edges = Vec::new();
        let mut slim_tests = Vec::new();
        let mut static_rows = Vec::new();
        let mut seen_edges = BTreeSet::new();
        let mut seen_static = BTreeSet::new();
        let mut seen_slim = BTreeSet::new();
        let mut content_cache: BTreeMap<String, String> = BTreeMap::new();
        let mut tests_by_file: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
        for (shard, file, packed) in &test_files {
            let Some((id, test_name)) = packed.split_once('\t') else {
                continue;
            };
            if id.is_empty() {
                continue;
            }
            tests_by_file
                .entry(file.clone())
                .or_default()
                .push((id.to_string(), test_name.to_string()));
            let _ = shard;
        }
        let mut crates = crate::cargo::Crates::new(&self.project_dir);
        for (file, tests) in &tests_by_file {
            let content = content_cache.entry(file.clone()).or_insert_with(|| {
                fs::read_to_string(self.project_dir.join(file)).unwrap_or_default()
            });
            let deps = extract::extract_deps_in(
                file,
                content,
                Some(&self.project_dir),
                self.allow_repo_extractor,
            );
            let resolved = resolved_import_files(&deps, &all_units);
            let test_shard = shard_owner(file, &shards);
            for path in &resolved {
                let code_shard = shard_owner(path, &shards);
                if code_shard == test_shard {
                    continue;
                }
                let key = format!("{file}|{path}");
                if seen_static.insert(key) {
                    static_rows.push(Value::object(vec![
                        ("test_file".into(), Value::String(file.clone())),
                        ("code_file".into(), Value::String(path.clone())),
                    ]));
                }
            }
            for (id, test_name) in tests {
                for dep in &deps {
                    for cid in match_dep(file, dep, &all_units, &resolved, &index) {
                        let code_file = all_units
                            .iter()
                            .find(|u| u.get("id").and_then(|v| v.as_str()) == Some(cid.as_str()))
                            .and_then(|u| u.get("file_path").and_then(|v| v.as_str()))
                            .unwrap_or("");
                        let code_shard = shard_owner(code_file, &shards);
                        if code_file.is_empty()
                            || code_shard == test_shard
                            || !crates.allows(file, code_file)
                        {
                            continue;
                        }
                        let key = format!("{id}|{cid}|{}", dep.dep_type);
                        if !seen_edges.insert(key) {
                            continue;
                        }
                        let weight =
                            extract::proximity_weight(file, code_file) * dep.confidence.sqrt();
                        edges.push(Value::object(vec![
                            ("test_id".into(), Value::String(id.clone())),
                            ("code_id".into(), Value::String(cid)),
                            ("code_file".into(), Value::String(code_file.into())),
                            ("edge_type".into(), Value::String(dep.dep_type.clone())),
                            ("weight".into(), Value::Float(weight)),
                        ]));
                        if seen_slim.insert(id.clone()) {
                            slim_tests.push(Value::object(vec![
                                ("id".into(), Value::String(id.clone())),
                                ("file_path".into(), Value::String(file.clone())),
                                ("name".into(), Value::String(test_name.clone())),
                            ]));
                        }
                    }
                }
            }
        }
        let mut import_edges = Vec::new();
        let mut seen_imports = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        for units in local_units.values() {
            for unit in units {
                let path = unit.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
                if !path.is_empty() && !looks_like_test(path) {
                    source_files.insert(path.to_string());
                }
            }
        }
        for rel in &source_files {
            let content = content_cache.entry(rel.clone()).or_insert_with(|| {
                fs::read_to_string(self.project_dir.join(rel)).unwrap_or_default()
            });
            let from_shard = shard_owner(rel, &shards);
            for dep in extract::extract_deps_in(
                rel,
                content,
                Some(&self.project_dir),
                self.allow_repo_extractor,
            ) {
                if dep.dep_type != "import" && dep.dep_type != "tainted_import" {
                    continue;
                }
                let Some(module) = dep.module_path.as_deref() else {
                    continue;
                };
                for cu in &all_units {
                    let path = cu.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
                    let name = cu.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    if name == dep.name && extract::matches_import_path(path, module) && path != rel
                    {
                        let to_shard = shard_owner(path, &shards);
                        if to_shard == from_shard {
                            continue;
                        }
                        let key = format!("{rel}|{path}");
                        if seen_imports.insert(key) {
                            import_edges.push(Value::object(vec![
                                ("importer_file".into(), Value::String(rel.clone())),
                                ("imported_file".into(), Value::String(path.into())),
                                ("confidence".into(), Value::Float(1.0)),
                            ]));
                        }
                    }
                }
            }
        }
        let mut bridge_files = BTreeSet::new();
        for edge in &import_edges {
            if let Some(file) = edge.get("importer_file").and_then(|v| v.as_str()) {
                bridge_files.insert(file.to_string());
            }
        }
        let mut bridge_units = Vec::new();
        let mut bridge_edges = Vec::new();
        let mut seen_bridge_units = BTreeSet::new();
        let mut seen_bridge_edges = BTreeSet::new();
        for file in &bridge_files {
            let owner = shard_owner(file, &shards);
            let Some(units) = local_units.get(owner) else {
                continue;
            };
            let mut ids = BTreeSet::new();
            for unit in units {
                if unit.get("file_path").and_then(|v| v.as_str()) != Some(file.as_str()) {
                    continue;
                }
                let id = unit
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if id.is_empty() || !seen_bridge_units.insert(id.clone()) {
                    continue;
                }
                ids.insert(id);
                bridge_units.push(unit.clone());
            }
            let Some(edges_here) = local_edges.get(owner) else {
                continue;
            };
            for edge in edges_here {
                let cid = edge.get("code_id").and_then(|v| v.as_str()).unwrap_or("");
                if !ids.contains(cid) {
                    continue;
                }
                let key = format!(
                    "{}|{cid}|{}",
                    edge.get("test_id").and_then(|v| v.as_str()).unwrap_or(""),
                    edge.get("edge_type").and_then(|v| v.as_str()).unwrap_or("")
                );
                if !seen_bridge_edges.insert(key) {
                    continue;
                }
                let mut row = edge.clone();
                row.insert("code_file", Value::String(file.clone()));
                bridge_edges.push(row);
            }
        }
        self.store.edit_and_save(|doc| {
            doc.insert("test_edges", Value::Array(edges));
            doc.insert("test_units", Value::Array(slim_tests));
            doc.insert("static_test_imports", Value::Array(static_rows));
            doc.insert("import_edges", Value::Array(import_edges));
            doc.insert("bridge_units", Value::Array(bridge_units));
            doc.insert("bridge_edges", Value::Array(bridge_edges));
        })?;
        Ok(())
    }

    fn analyze_unassigned(
        &mut self,
        files: &[String],
        update: bool,
    ) -> Result<Option<Value>, String> {
        let rest: BTreeSet<String> = files
            .iter()
            .filter(|f| shard_name_for(f, &self.shards).is_none())
            .cloned()
            .collect();
        let snapshot = self
            .store
            .dir()
            .join("shards")
            .join(UNASSIGNED_SHARD)
            .join(store::STORE_NAME);
        if rest.is_empty() {
            if update || !snapshot.exists() {
                return Ok(None);
            }
            let mut sub = self.open_shard(UNASSIGNED_SHARD)?;
            sub.only_files = Some(BTreeSet::new());
            return Ok(Some(sub.analyze()?));
        }
        let mut sub = self.open_shard(UNASSIGNED_SHARD)?;
        sub.only_files = Some(rest);
        if update {
            Ok(Some(sub.update()?))
        } else {
            Ok(Some(sub.analyze()?))
        }
    }

    pub(super) fn analyze_all_shards(&mut self) -> Result<Value, String> {
        let git = self.git.fork();
        let files = self.scan_code_files(&git);
        let shards = self.shards.clone();
        let mut scanned = 0i64;
        for (name, _) in &shards {
            let only: BTreeSet<String> = files
                .iter()
                .filter(|f| shard_name_for(f, &shards) == Some(name.as_str()))
                .cloned()
                .collect();
            if only.is_empty() {
                continue;
            }
            let mut sub = self.open_shard(name)?;
            sub.only_files = Some(only);
            let summary = sub.analyze()?;
            scanned += summary
                .get("code_files_scanned")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
        }
        if let Some(summary) = self.analyze_unassigned(&files, false)? {
            scanned += summary
                .get("code_files_scanned")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
        }
        self.rebuild_cross_shard()?;
        Ok(Value::object(vec![
            ("code_files_scanned".into(), Value::Int(scanned)),
            ("shards".into(), Value::Int(shards.len() as i64)),
        ]))
    }

    pub(super) fn update_all_shards(&mut self) -> Result<Value, String> {
        let git = self.git.fork();
        let files = self.scan_code_files(&git);
        let shards = self.shards.clone();
        let mut updated = 0i64;
        let mut commits = 0i64;
        let mut skipped = true;
        for (name, _) in &shards {
            let only: BTreeSet<String> = files
                .iter()
                .filter(|f| shard_name_for(f, &shards) == Some(name.as_str()))
                .cloned()
                .collect();
            if only.is_empty() {
                continue;
            }
            let mut sub = self.open_shard(name)?;
            sub.only_files = Some(only);
            let summary = sub.update()?;
            updated += summary
                .get("files_updated")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            commits += summary
                .get("new_commits")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            if summary
                .get("edge_rebuild_skipped")
                .and_then(|v| v.as_bool())
                != Some(true)
            {
                skipped = false;
            }
        }
        if let Some(summary) = self.analyze_unassigned(&files, true)? {
            updated += summary
                .get("files_updated")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            commits += summary
                .get("new_commits")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            if summary
                .get("edge_rebuild_skipped")
                .and_then(|v| v.as_bool())
                != Some(true)
            {
                skipped = false;
            }
        }
        if !skipped {
            self.rebuild_cross_shard()?;
        }
        Ok(Value::object(vec![
            ("files_updated".into(), Value::Int(updated)),
            ("new_commits".into(), Value::Int(commits)),
            ("edge_rebuild_skipped".into(), Value::Bool(skipped)),
        ]))
    }

    pub fn start_job(&mut self, kind: &str) -> Result<Value, String> {
        if kind != "analyze" && kind != "update" {
            return Ok(Value::object(vec![
                ("status".into(), Value::String("error".into())),
                (
                    "message".into(),
                    Value::String("kind must be analyze or update".into()),
                ),
            ]));
        }
        let id = {
            let mut jobs = job_lock().lock().map_err(|e| e.to_string())?;
            if let Some(existing) = jobs.iter().find(|j| {
                j.storage == self.store.dir() && (j.status == "queued" || j.status == "running")
            }) {
                return Ok(Value::object(vec![
                    ("status".into(), Value::String("error".into())),
                    (
                        "message".into(),
                        Value::String("a job is already running".into()),
                    ),
                    ("job_id".into(), Value::String(existing.id.clone())),
                ]));
            }
            let id = format!(
                "job-{}",
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            );
            jobs.push(LiveJob {
                id: id.clone(),
                status: "queued".into(),
                progress: 0,
                cancel: false,
                project: self.project_dir.clone(),
                storage: self.store.dir().to_path_buf(),
                kind: kind.to_string(),
                directory: self.directory.clone(),
                result: None,
                error: None,
                started: std::time::Instant::now(),
            });
            id
        };
        let id_for_store = id.clone();
        let kind_for_store = kind.to_string();
        let started_at = now_secs();
        self.store.edit_and_save(|doc| {
            if doc.get("jobs").and_then(|v| v.as_array()).is_none() {
                doc.insert("jobs", Value::Array(Vec::new()));
            }
            if let Some(rows) = doc.get_mut("jobs").and_then(|v| v.as_array_mut()) {
                rows.push(Value::object(vec![
                    ("job_id".into(), Value::String(id_for_store)),
                    ("status".into(), Value::String("queued".into())),
                    ("kind".into(), Value::String(kind_for_store)),
                    ("progress_pct".into(), Value::Int(0)),
                    ("cancel".into(), Value::Bool(false)),
                    ("started_at".into(), Value::Float(started_at)),
                ]));
            }
        })?;
        let id_thread = id.clone();
        let (include_ignored, allow_repo_extractor) =
            (self.include_ignored, self.allow_repo_extractor);
        thread::spawn(move || {
            let (project, storage, kind, directory) = {
                let guard = job_lock().lock().ok();
                let Some(jobs) = guard else { return };
                let Some(job) = jobs.iter().find(|j| j.id == id_thread) else {
                    return;
                };
                (
                    job.project.clone(),
                    job.storage.clone(),
                    job.kind.clone(),
                    job.directory.clone(),
                )
            };
            set_job(&id_thread, "running", 1);
            let mut engine = match Engine::open(&project, Some(&storage)) {
                Ok(engine) => engine,
                Err(err) => {
                    set_job_outcome(&id_thread, None, Some(err));
                    set_job(&id_thread, "failed", 0);
                    return;
                }
            };
            engine.active_job = Some(id_thread.clone());
            engine.directory = directory;
            engine.include_ignored = include_ignored;
            engine.allow_repo_extractor = allow_repo_extractor;
            let result = if kind == "update" {
                engine.update()
            } else {
                engine.analyze()
            };
            if job_over_time(&id_thread) {
                let limit = job_time_limit().as_secs();
                set_job_outcome(&id_thread, None, Some(format!("stopped at the job time limit ({limit} s, CHISEL_JOB_TIME_LIMIT_SECS); raise it, or analyze one folder with directory")));
                engine.note_job(&id_thread, "failed", 0);
                return;
            }
            match result {
                Ok(value) => {
                    let status = value
                        .get("status")
                        .and_then(|s| s.as_str())
                        .map(|s| s.to_string());
                    if status.as_deref() == Some("cancelled")
                        || job_should_stop(&id_thread, engine.store.dir())
                    {
                        engine.note_job(&id_thread, "cancelled", 0);
                    } else {
                        set_job_outcome(&id_thread, Some(value), None);
                        engine.note_job(&id_thread, "completed", 100);
                    }
                }
                Err(err) => {
                    set_job_outcome(&id_thread, None, Some(err));
                    engine.note_job(&id_thread, "failed", 0);
                }
            }
        });
        Ok(Value::object(vec![
            ("job_id".into(), Value::String(id)),
            ("status".into(), Value::String("queued".into())),
            ("kind".into(), Value::String(kind.to_string())),
        ]))
    }

    /// One job's answer: top-level `status` (`queued`, `running`, `completed`, `failed`,
    /// `cancelled`, `not_found`) and `summary`, one line; a failure names its cause and the next
    /// call. `completed` carries the job's reply in `result`, `failed` its `error`.
    pub fn job_status_value(&mut self, id: &str) -> Value {
        let live = job_lock().lock().ok().and_then(|jobs| {
            jobs.iter().find(|j| j.id == id).map(|j| {
                (
                    j.status.clone(),
                    j.kind.clone(),
                    j.progress,
                    j.result.clone(),
                    j.error.clone(),
                    j.started.elapsed().as_secs(),
                )
            })
        });
        let (status, kind, pct, result, error, secs) = match live {
            Some(found) => found,
            None => {
                self.store.reload().ok();
                let row = self
                    .store
                    .array("jobs")
                    .into_iter()
                    .find(|row| row.get("job_id").and_then(|v| v.as_str()) == Some(id));
                match row {
                    Some(row) => (
                        row.get("status")
                            .and_then(|v| v.as_str())
                            .unwrap_or("running")
                            .to_string(),
                        row.get("kind")
                            .and_then(|v| v.as_str())
                            .unwrap_or("analyze")
                            .to_string(),
                        row.get("progress_pct")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(0),
                        None,
                        None,
                        0,
                    ),
                    None => {
                        return Value::object(vec![
                            ("status".into(), Value::String("not_found".into())),
                            ("job_id".into(), Value::String(id.into())),
                            ("summary".into(), Value::String(format!("No job {id} in this server or its snapshot. A job lives as long as the process that started it; call analyze to run it again."))),
                        ]);
                    }
                }
            }
        };
        // A stop asked for and not yet observed is still running.
        let cancel_requested = status == "cancel_requested";
        let status = if cancel_requested {
            "running".to_string()
        } else {
            status
        };
        let summary = match status.as_str() {
            "queued" => format!("{kind} job {id} is queued."),
            "running" => format!("{kind} job {id} is running ({pct}%, {secs} s so far)."),
            "completed" => match &result {
                Some(r) => format!("{kind} completed: {}.", result_counts(r)),
                None => format!("{kind} job {id} completed."),
            },
            "failed" => format!("{kind} failed: {}. Call {kind} again once that is fixed.", error.as_deref().unwrap_or("no cause recorded")),
            "cancelled" => format!("{kind} job {id} was cancelled; the snapshot is as it was before it. Call {kind} to run it again."),
            other => format!("{kind} job {id}: {other}."),
        };
        let mut pairs = vec![
            ("status".into(), Value::String(status)),
            ("summary".into(), Value::String(summary)),
            ("job_id".into(), Value::String(id.into())),
            ("kind".into(), Value::String(kind)),
            ("progress_pct".into(), Value::Int(pct)),
        ];
        if cancel_requested {
            pairs.push(("cancel_requested".into(), Value::Bool(true)));
        }
        if let Some(result) = result {
            pairs.push(("result".into(), result));
        }
        if let Some(error) = error {
            pairs.push(("error".into(), Value::String(error)));
        }
        Value::object(pairs)
    }

    /// `job_status`, after waiting up to `wait` for the job to leave `queued`/`running`.
    pub fn wait_job(&mut self, id: &str, wait: Duration) -> Value {
        let bounded = wait.min(Duration::from_secs(MAX_JOB_TIME_LIMIT_SECS + 60));
        let deadline = std::time::Instant::now()
            .checked_add(bounded)
            .or_else(|| std::time::Instant::now().checked_add(Duration::from_secs(600)));
        loop {
            let status = self.job_status_value(id);
            let busy = matches!(
                status.get("status").and_then(|v| v.as_str()),
                Some("queued" | "running")
            );
            if !busy || deadline.is_some_and(|d| std::time::Instant::now() >= d) {
                return status;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// `analyze` or `update` over MCP: run as a job, wait up to `wait` (by default until it
    /// ends), and return its reply; still running then, `status: "running"` with the `job_id`.
    /// A job already running on this snapshot is waited for instead of starting another.
    pub(super) fn run_bounded(&mut self, kind: &str, wait: Duration) -> Result<Value, String> {
        let begun = std::time::Instant::now();
        let started = self.start_job(kind)?;
        let Some(id) = started
            .get("job_id")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
        else {
            return Ok(started);
        };
        let other = started.get("status").and_then(|v| v.as_str()) == Some("error");
        let status = self.wait_job(&id, wait);
        match status.get("status").and_then(|v| v.as_str()) {
            Some("completed") if !other => {
                // The job wrote the snapshot from its own engine: read it here too.
                let _ = self.store.reload();
                Ok(status.get("result").cloned().unwrap_or(status))
            }
            Some("failed") if !other => Err(status
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("job failed")
                .to_string()),
            Some(state @ ("queued" | "running")) => {
                let job_kind = status
                    .get("kind")
                    .and_then(|v| v.as_str())
                    .unwrap_or(kind)
                    .to_string();
                let pct = status
                    .get("progress_pct")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                let secs = begun.elapsed().as_secs();
                let job_status = self.tool_name("job_status");
                let summary = if other {
                    format!("A {job_kind} job ({id}) was already running and is at {pct}% after {secs} s more. Call {job_status} with job_id {id}: it waits until the job ends and returns the result.")
                } else {
                    format!("{kind} is still running after {secs} s ({pct}%) as job {id}. Call {job_status} with job_id {id}: it waits until the job ends and returns the result.")
                };
                Ok(Value::object(vec![
                    ("status".into(), Value::String(state.into())),
                    ("summary".into(), Value::String(summary)),
                    ("job_id".into(), Value::String(id.clone())),
                    ("kind".into(), Value::String(job_kind)),
                    ("progress_pct".into(), Value::Int(pct)),
                ]))
            }
            // Another job finished (or was cancelled) while this call waited: do this one now.
            _ if other => self.run_bounded(kind, wait.saturating_sub(begun.elapsed())),
            _ => Ok(status),
        }
    }

    pub fn cancel_job_value(&mut self, id: &str) -> Value {
        if id.is_empty()
            || id.contains('/')
            || id.contains('\\')
            || id.contains("..")
            || id.contains('\0')
        {
            return Value::object(vec![
                ("status".into(), Value::String("error".into())),
                (
                    "message".into(),
                    Value::String(format!("unknown job: {id}")),
                ),
            ]);
        }
        let mut known_live = false;
        if let Ok(mut jobs) = job_lock().lock() {
            if let Some(job) = jobs.iter_mut().find(|j| j.id == id) {
                job.cancel = true;
                known_live = true;
            }
        }
        self.store.reload().ok();
        let known_store = self
            .store
            .rows("jobs")
            .iter()
            .any(|row| row.get("job_id").and_then(|v| v.as_str()) == Some(id));
        if !known_live && !known_store {
            return Value::object(vec![
                ("status".into(), Value::String("error".into())),
                (
                    "message".into(),
                    Value::String(format!("unknown job: {id}")),
                ),
            ]);
        }
        let flag = job_cancel_path(self.store.dir(), id);
        let _ = fs::write(&flag, b"1");
        let id_owned = id.to_string();
        for _ in 0..3 {
            let res = self.store.edit_and_save(|doc| {
                if let Some(rows) = doc.get_mut("jobs").and_then(|v| v.as_array_mut()) {
                    for row in rows.iter_mut() {
                        if row.get("job_id").and_then(|v| v.as_str()) == Some(id_owned.as_str()) {
                            row.insert("cancel", Value::Bool(true));
                            let cur = row.get("status").and_then(|v| v.as_str()).unwrap_or("");
                            if matches!(cur, "" | "queued" | "running") {
                                row.insert("status", Value::String("cancel_requested".into()));
                            }
                        }
                    }
                }
            });
            if res.is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(15));
        }
        Value::object(vec![
            ("job_id".into(), Value::String(id.into())),
            ("status".into(), Value::String("cancel_requested".into())),
        ])
    }

    pub(super) fn note_job(&mut self, id: &str, status: &str, pct: i64) {
        let cancel_exists = job_cancel_path(self.store.dir(), id).exists();
        let status = if cancel_exists { "cancelled" } else { status };
        set_job(id, status, pct);
        let id_owned = id.to_string();
        let status_owned = status.to_string();
        for _ in 0..5 {
            let res = self.store.edit_and_save(|doc| {
                if doc.get("jobs").and_then(|v| v.as_array()).is_none() {
                    doc.insert("jobs", Value::Array(Vec::new()));
                }
                if let Some(rows) = doc.get_mut("jobs").and_then(|v| v.as_array_mut()) {
                    let mut found = false;
                    for row in rows.iter_mut() {
                        if row.get("job_id").and_then(|v| v.as_str()) == Some(id_owned.as_str()) {
                            row.insert("status", Value::String(status_owned.clone()));
                            row.insert("progress_pct", Value::Int(pct));
                            if status_owned == "cancelled" || status_owned == "cancel_requested" {
                                row.insert("cancel", Value::Bool(true));
                            }
                            found = true;
                        }
                    }
                    if !found {
                        rows.push(Value::object(vec![
                            ("job_id".into(), Value::String(id_owned.clone())),
                            ("status".into(), Value::String(status_owned.clone())),
                            ("kind".into(), Value::String("analyze".into())),
                            ("progress_pct".into(), Value::Int(pct)),
                            ("cancel".into(), Value::Bool(status_owned == "cancelled")),
                        ]));
                    }
                }
            });
            if res.is_ok() {
                return;
            }
            thread::sleep(Duration::from_millis(15));
        }
    }

    pub(super) fn cleanup_orphaned_results(&mut self) -> i64 {
        let ids: BTreeSet<String> = self
            .store
            .array("test_units")
            .into_iter()
            .filter_map(|u| u.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()))
            .collect();
        if ids.is_empty() {
            return 0;
        }
        let before = self.store.array("test_results").len();
        let kept: Vec<Value> = self
            .store
            .array("test_results")
            .into_iter()
            .filter(|row| {
                row.get("test_id")
                    .and_then(|v| v.as_str())
                    .is_some_and(|id| ids.contains(id))
            })
            .collect();
        let removed = before.saturating_sub(kept.len()) as i64;
        if removed > 0 {
            self.store.doc.insert("test_results", Value::Array(kept));
        }
        removed
    }
}

/// `(commit, new path)` of every rename in numstat rows (`a/{x => y}/b`).
fn rename_targets<'a>(rows: impl Iterator<Item = (&'a str, &'a str)>) -> HashSet<(String, String)> {
    rows.filter_map(|(hash, path)| {
        Some((
            hash.to_string(),
            history_churn::numstat_rename_target(path)?,
        ))
    })
    .collect()
}

/// Type name -> files that define it (struct, enum, class, trait).
pub(super) fn type_files(code_units: &[Value]) -> HashMap<String, BTreeSet<String>> {
    let mut out: HashMap<String, BTreeSet<String>> = HashMap::new();
    for u in code_units {
        let kind = u.get("unit_type").and_then(|v| v.as_str()).unwrap_or("");
        if !matches!(kind, "struct" | "enum" | "class" | "trait" | "interface") {
            continue;
        }
        if let (Some(name), Some(file)) = (
            u.get("name").and_then(|v| v.as_str()),
            u.get("file_path").and_then(|v| v.as_str()),
        ) {
            out.entry(name.to_string())
                .or_default()
                .insert(file.to_string());
        }
    }
    out
}

/// Types a file declares or implements: the name after `struct`, `enum`, `trait`, `union`,
/// `type`, `class`, `impl` (skipping generics) and `for`. One pass per file.
pub(super) fn declared_types(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let words: Vec<&str> = text
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '<' || c == '>'))
        .filter(|w| !w.is_empty())
        .collect();
    for pair in words.windows(2) {
        let kw = pair[0].split('<').next().unwrap_or("");
        if matches!(
            kw,
            "struct" | "enum" | "trait" | "union" | "type" | "class" | "impl" | "for"
        ) {
            let name: String = pair[1]
                .trim_start_matches(['<', '>'])
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if name.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                out.insert(name);
            }
        }
    }
    out
}

/// The crate directory of a path (`crates/a/src/x.rs` -> `crates/a`), `""` for a root crate.
pub(super) fn crate_dir(path: &str) -> &str {
    for marker in ["/src/", "/tests/", "/benches/", "/examples/"] {
        if let Some(p) = path.find(marker) {
            return &path[..p];
        }
    }
    if ["src/", "tests/", "benches/", "examples/"]
        .iter()
        .any(|m| path.starts_with(m))
    {
        return "";
    }
    path.rsplit_once('/').map(|(d, _)| d).unwrap_or("")
}

/// Path segments of a file, as Rust names them (`-` becomes `_`, `.rs` dropped).
pub(super) fn path_segments(path: &str) -> Vec<String> {
    path.trim_end_matches(".rs")
        .split('/')
        .map(|s| s.replace('-', "_"))
        .collect()
}

/// Of the files defining a called name, keep those the call site points at.
#[allow(clippy::too_many_arguments)]
pub(super) fn narrow_by_call_site(
    test_file: &str,
    name: &str,
    matched: Vec<String>,
    site: Option<&extract::calls::CallSite>,
    uses: &HashMap<String, Vec<Vec<String>>>,
    id_file: &HashMap<&str, &str>,
    type_files: &HashMap<String, BTreeSet<String>>,
    declares: &mut dyn FnMut(&str, &str) -> bool,
) -> Vec<String> {
    let files: BTreeSet<&str> = matched
        .iter()
        .filter_map(|c| id_file.get(c.as_str()).copied())
        .collect();
    let (Some(site), true) = (site, files.len() > 1) else {
        return matched;
    };
    let mut keep: BTreeSet<&str> = BTreeSet::new();
    let by_segments = |segs: &[String]| -> Vec<&str> {
        let wanted: Vec<&String> = segs
            .iter()
            .filter(|s| !matches!(s.as_str(), "crate" | "self" | "super") && s.as_str() != name)
            .collect();
        let score = |f: &str| {
            let fs = path_segments(f);
            wanted
                .iter()
                .filter(|w| fs.iter().any(|s| s == w.as_str()))
                .count()
        };
        let best = files.iter().map(|f| score(f)).max().unwrap_or(0);
        if best == 0 {
            return Vec::new();
        }
        files.iter().copied().filter(|f| score(f) == best).collect()
    };
    // `use std::cell::Cell;` makes `Cell::new` the standard library's, whatever the workspace defines.
    let from_std = |q: &str| {
        uses.get(q).is_some_and(|paths| {
            paths.iter().all(|p| {
                p.first()
                    .is_some_and(|s| matches!(s.as_str(), "std" | "core" | "alloc"))
            })
        })
    };
    for q in &site.quals {
        if from_std(q) {
            continue;
        }
        if q == "Self" || q == "self" || q == "super" {
            keep.extend(files.iter().copied().filter(|f| *f == test_file));
        } else if q.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
            // Types the unit extractor saw, else a declaration in the candidate file's text.
            match type_files.get(q) {
                Some(defs) => keep.extend(files.iter().copied().filter(|f| defs.contains(*f))),
                None => keep.extend(files.iter().copied().filter(|f| declares(f, q))),
            }
        } else {
            keep.extend(by_segments(std::slice::from_ref(q)));
        }
    }
    if site.free {
        match uses.get(name) {
            Some(paths) => {
                for p in paths {
                    keep.extend(by_segments(p));
                }
            }
            None => {
                if files.contains(test_file) {
                    keep.insert(test_file);
                } else {
                    let own = crate_dir(test_file);
                    keep.extend(files.iter().copied().filter(|f| crate_dir(f) == own));
                    for p in uses.get("*").into_iter().flatten() {
                        keep.extend(by_segments(p));
                    }
                }
            }
        }
    }
    // A name with only a few definitions is kept whole when nothing narrowed it.
    if keep.is_empty() && files.len() <= 3 && (site.free || site.method) {
        return matched;
    }
    matched
        .into_iter()
        .filter(|c| id_file.get(c.as_str()).is_some_and(|f| keep.contains(f)))
        .collect()
}

/// A test's own lines, then the bodies of same-file non-test functions it calls (one level).
fn test_body_with_helpers(content: &str, test: &Value, units: &[CodeUnit]) -> String {
    let lines: Vec<&str> = content.lines().collect();
    let slice = |start: usize, end: usize| -> String {
        let start = start.max(1);
        lines
            .iter()
            .skip(start - 1)
            .take(end.saturating_sub(start - 1))
            .copied()
            .collect::<Vec<_>>()
            .join("\n")
    };
    let start = test
        .get("line_start")
        .and_then(|v| v.as_i64())
        .unwrap_or(1)
        .max(1) as usize;
    let end = test
        .get("line_end")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        .max(0) as usize;
    let mut text = slice(start, end);
    let called = extract::calls::call_sites_scoped(&text);
    for u in units {
        if is_test_unit_type(&u.unit_type) || (u.line_start >= start && u.line_end <= end) {
            continue;
        }
        if called
            .get(&u.name)
            .is_some_and(|s| s.free || s.quals.iter().any(|q| q == "Self" || q == "self"))
        {
            text.push('\n');
            text.push_str(&slice(u.line_start, u.line_end));
        }
    }
    text
}

fn unit_churn_from(
    commits: &[crate::git::Commit],
    file: &str,
) -> (i64, i64, i64, i64, String, f64) {
    let now = impact::now_unix();
    let mut dates = Vec::new();
    let mut authors = BTreeSet::new();
    let mut ins = 0i64;
    let mut del = 0i64;
    let mut last = String::new();
    for commit in commits {
        if impact::parse_iso_unix(&commit.date).is_none() {
            continue;
        }
        dates.push(commit.date.clone());
        authors.insert(commit.author.clone());
        if last.is_empty() || commit.date > last {
            last = commit.date.clone();
        }
        for item in &commit.files {
            if item.path.is_empty() || item.path == file {
                ins += item.insertions;
                del += item.deletions;
            }
        }
    }
    let score = impact::churn_score(&dates, now);
    (
        dates.len() as i64,
        authors.len() as i64,
        ins,
        del,
        last,
        score,
    )
}

fn backfill_heuristic(
    test_units: &[Value],
    edges: &mut Vec<Value>,
    code_units: &[Value],
    crates: &mut crate::cargo::Crates,
) {
    let mut file_of: BTreeMap<String, String> = BTreeMap::new();
    for unit in test_units {
        let id = unit.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let file = unit.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
        if !id.is_empty() {
            file_of.insert(id.to_string(), file.to_string());
        }
    }
    let mut covered: BTreeSet<String> = BTreeSet::new();
    for edge in edges.iter() {
        let tid = edge.get("test_id").and_then(|v| v.as_str()).unwrap_or("");
        if let Some(file) = file_of.get(tid) {
            covered.insert(file.clone());
        }
    }
    let mut by_stem: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for code in code_units {
        let path = code.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
        let cid = code.get("id").and_then(|v| v.as_str()).unwrap_or("");
        if path.is_empty() || cid.is_empty() || path.contains(".test.") || path.contains(".spec.") {
            continue;
        }
        let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
        let base_stem = base.split('.').next().unwrap_or(base).to_ascii_lowercase();
        if base_stem.is_empty() {
            continue;
        }
        by_stem
            .entry(base_stem)
            .or_default()
            .push((path.to_string(), cid.to_string()));
    }
    let mut seen = BTreeSet::new();
    for unit in test_units {
        let file = unit.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
        let tid = unit.get("id").and_then(|v| v.as_str()).unwrap_or("");
        if file.is_empty() || tid.is_empty() || covered.contains(file) {
            continue;
        }
        let stem = source_stem(file).to_ascii_lowercase();
        let Some(cands) = by_stem.get(&stem) else {
            continue;
        };
        for (path, cid) in cands {
            if path == file || !crates.allows(file, path) {
                continue;
            }
            let key = format!("{tid}|{cid}|heuristic");
            if !seen.insert(key) {
                continue;
            }
            edges.push(Value::object(vec![
                ("test_id".into(), Value::String(tid.into())),
                ("code_id".into(), Value::String(cid.clone())),
                ("edge_type".into(), Value::String("heuristic".into())),
                ("weight".into(), Value::Float(0.2)),
                ("owner".into(), Value::String(String::new())),
            ]));
        }
    }
}

fn source_stem(test_file: &str) -> String {
    let base = test_file.rsplit(['/', '\\']).next().unwrap_or(test_file);
    let mut stem = base.split('.').next().unwrap_or(base).to_string();
    for affix in ["_test", "Test", "_spec", "Spec"] {
        if let Some(rest) = stem.strip_suffix(affix) {
            if !rest.is_empty() {
                stem = rest.to_string();
                break;
            }
        }
    }
    for affix in ["test_", "Test"] {
        if let Some(rest) = stem.strip_prefix(affix) {
            if !rest.is_empty() {
                stem = rest.to_string();
                break;
            }
        }
    }
    stem
}
