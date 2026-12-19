use super::*;
use crate::json::Value;

fn canonicalize_best_effort(path: &Path) -> Option<PathBuf> {
    if let Ok(real) = path.canonicalize() {
        return Some(real);
    }
    let mut tail = Vec::new();
    let mut cur = path;
    while let Some(parent) = cur.parent() {
        let name = cur.file_name()?;
        tail.push(name.to_os_string());
        if let Ok(real_parent) = parent.canonicalize() {
            let mut out = real_parent;
            for part in tail.into_iter().rev() {
                out.push(part);
            }
            return Some(out);
        }
        cur = parent;
    }
    None
}

impl Engine {
    /// Normalizes a lock key to a canonical project-relative `/`-separated path when it falls
    /// inside `project_dir`, resolving symlinks (`/tmp` -> `/private/tmp`) and on-disk APFS casing.
    fn normalize_lock_path(&self, raw: &str) -> String {
        if raw.is_empty() {
            return String::new();
        }
        let slashed = raw.replace('\\', "/");
        let path = Path::new(raw);
        let mut trimmed = slashed.as_str();
        while let Some(rest) = trimmed.strip_prefix("./") {
            trimmed = rest;
        }
        let candidate = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.project_dir.join(trimmed)
        };
        if let (Some(real_root), Some(real_path)) = (
            canonicalize_best_effort(&self.project_dir),
            canonicalize_best_effort(&candidate),
        ) {
            if let Ok(rel) = real_path.strip_prefix(&real_root) {
                return rel.to_string_lossy().replace('\\', "/");
            }
        }
        if path.is_absolute() {
            if let Ok(rel) = path.strip_prefix(&self.project_dir) {
                return rel.to_string_lossy().replace('\\', "/");
            }
        }
        trimmed.to_string()
    }

    fn lock_key_matches(&self, stored: &str, query: &str) -> bool {
        let a = self.normalize_lock_path(stored);
        let b = self.normalize_lock_path(query);
        if a == b {
            return true;
        }
        #[cfg(any(target_os = "macos", windows))]
        if a.eq_ignore_ascii_case(&b) {
            // Only distinguish case-only variants when both exist as distinct files (case-sensitive volume).
            let pa = self.project_dir.join(&a);
            let pb = self.project_dir.join(&b);
            if let (Ok(ra), Ok(rb)) = (pa.canonicalize(), pb.canonicalize()) {
                return ra == rb;
            }
            return true;
        }
        false
    }

    pub(super) fn active_locks(&self) -> Vec<Value> {
        let now = now_secs();
        self.store
            .array("file_locks")
            .into_iter()
            .filter(|l| l.get("expires_at").and_then(|v| v.as_f64()).unwrap_or(0.0) >= now)
            .collect()
    }

    pub(super) fn file_lock_tool(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        self.store.reload().map_err(|e| e.to_string())?;
        let raw_file = args.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
        let file = self.normalize_lock_path(raw_file);
        let agent = args
            .get("agent_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let ttl = args.get("ttl").and_then(|v| v.as_i64()).unwrap_or(300);
        if matches!(name, "acquire_file_lock" | "refresh_file_lock") && ttl <= 0 {
            return Err("status=error ttl must be greater than 0".into());
        }
        let purpose = args
            .get("purpose")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        self.drop_expired_locks();
        match name {
            "acquire_file_lock" => {
                let existing = self.active_locks().into_iter().find(|l| {
                    l.get("file_path")
                        .and_then(|v| v.as_str())
                        .is_some_and(|fp| self.lock_key_matches(fp, &file))
                });
                if let Some(lock) = existing {
                    let holder = lock.get("agent_id").and_then(|v| v.as_str()).unwrap_or("");
                    if holder != agent {
                        let status = self.lock_status(&file);
                        let ttl = status
                            .get("ttl_remaining")
                            .and_then(|v| v.as_f64())
                            .unwrap_or(0.0);
                        let mut refused = vec![
                            ("acquired".into(), Value::Bool(false)),
                            ("holder".into(), Value::String(holder.into())),
                            (
                                "expires_at".into(),
                                lock.get("expires_at").cloned().unwrap_or(Value::Null),
                            ),
                            ("ttl_remaining".into(), Value::Float(ttl)),
                        ];
                        if let Some(p) = lock.get("purpose").filter(|v| !matches!(v, Value::Null)) {
                            refused.push(("purpose".into(), p.clone()));
                        }
                        refused.push(("reason".into(), Value::String(format!("{holder} holds this lock for {ttl}s more. Work on another file, or retry after it expires."))));
                        return Ok(Value::object(refused));
                    }
                }
                let now = now_secs();
                let expires = now + ttl as f64;
                let kept: Vec<Value> = self
                    .store
                    .array("file_locks")
                    .into_iter()
                    .filter(|l| {
                        !l.get("file_path")
                            .and_then(|v| v.as_str())
                            .is_some_and(|fp| self.lock_key_matches(fp, &file))
                    })
                    .collect();
                self.store.doc.insert("file_locks", Value::Array(kept));
                self.store.array_mut("file_locks").push(Value::object(vec![
                    ("file_path".into(), Value::String(file.clone())),
                    ("agent_id".into(), Value::String(agent)),
                    ("acquired_at".into(), Value::Float(now)),
                    ("expires_at".into(), Value::Float(expires)),
                    (
                        "purpose".into(),
                        purpose.map(Value::String).unwrap_or(Value::Null),
                    ),
                ]));
                self.store.save()?;
                Ok(Value::object(vec![
                    ("acquired".into(), Value::Bool(true)),
                    ("holder".into(), Value::Null),
                    ("expires_at".into(), Value::Float(expires)),
                ]))
            }
            "release_file_lock" => {
                let before = self.store.array("file_locks");
                let held = before.iter().any(|l| {
                    l.get("file_path")
                        .and_then(|v| v.as_str())
                        .is_some_and(|fp| self.lock_key_matches(fp, &file))
                        && l.get("agent_id").and_then(|v| v.as_str()) == Some(agent.as_str())
                });
                let kept: Vec<Value> = before
                    .into_iter()
                    .filter(|l| {
                        !(l.get("file_path")
                            .and_then(|v| v.as_str())
                            .is_some_and(|fp| self.lock_key_matches(fp, &file))
                            && l.get("agent_id").and_then(|v| v.as_str()) == Some(agent.as_str()))
                    })
                    .collect();
                self.store.doc.insert("file_locks", Value::Array(kept));
                self.store.save()?;
                if held {
                    return Ok(Value::object(vec![("released".into(), Value::Bool(true))]));
                }
                Ok(self.not_held("released", &file, &agent))
            }
            "refresh_file_lock" => {
                let now = now_secs();
                let expires = now + ttl as f64;
                let mut ok = false;
                let normalized_keys: Vec<bool> = self
                    .store
                    .array("file_locks")
                    .iter()
                    .map(|l| {
                        l.get("file_path")
                            .and_then(|v| v.as_str())
                            .is_some_and(|fp| self.lock_key_matches(fp, &file))
                            && l.get("agent_id").and_then(|v| v.as_str()) == Some(agent.as_str())
                    })
                    .collect();
                for (lock, matched) in self
                    .store
                    .array_mut("file_locks")
                    .iter_mut()
                    .zip(normalized_keys)
                {
                    if matched {
                        lock.insert("expires_at", Value::Float(expires));
                        ok = true;
                    }
                }
                self.store.save()?;
                if !ok {
                    return Ok(self.not_held("refreshed", &file, &agent));
                }
                Ok(Value::object(vec![
                    ("refreshed".into(), Value::Bool(true)),
                    ("expires_at".into(), Value::Float(expires)),
                ]))
            }
            "check_file_lock" => Ok(self.lock_status(&file)),
            "check_locks" => {
                let paths = args
                    .get("file_paths")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_else(|| {
                        if file.is_empty() {
                            Vec::new()
                        } else {
                            vec![file]
                        }
                    });
                let mut conflicts = Vec::new();
                for fp in &paths {
                    let status = self.lock_status(fp);
                    if status.get("locked").and_then(|v| v.as_bool()) == Some(true) {
                        conflicts.push(Value::object(vec![
                            ("file_path".into(), Value::String(fp.clone())),
                            (
                                "holder".into(),
                                status.get("holder").cloned().unwrap_or(Value::Null),
                            ),
                            (
                                "expires_at".into(),
                                status.get("expires_at").cloned().unwrap_or(Value::Null),
                            ),
                            (
                                "ttl_remaining".into(),
                                status.get("ttl_remaining").cloned().unwrap_or(Value::Null),
                            ),
                            (
                                "stale".into(),
                                status.get("stale").cloned().unwrap_or(Value::Bool(false)),
                            ),
                        ]));
                    }
                }
                Ok(Value::object(vec![
                    ("conflicts".into(), Value::Array(conflicts)),
                    ("checked".into(), Value::Int(paths.len() as i64)),
                ]))
            }
            "list_file_locks" => {
                let agent_filter = args
                    .get("agent_id")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let now = now_secs();
                let mut locks = Vec::new();
                for lock in self.active_locks() {
                    if let Some(agent) = agent_filter.as_deref() {
                        if lock.get("agent_id").and_then(|v| v.as_str()) != Some(agent) {
                            continue;
                        }
                    }
                    let expires = lock
                        .get("expires_at")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(now);
                    let mut row = lock;
                    row.insert(
                        "ttl_remaining",
                        Value::Float(crate::json::py_round((expires - now).max(0.0), 1)),
                    );
                    locks.push(row);
                }
                let total = locks.len() as i64;
                Ok(Value::object(vec![
                    ("locks".into(), Value::Array(locks)),
                    ("total".into(), Value::Int(total)),
                ]))
            }
            _ => Err("unreachable".into()),
        }
    }

    /// `{<flag>: false, reason, holder?}` for a release or refresh by an agent that does not hold the lock.
    fn not_held(&self, flag: &str, file: &str, agent: &str) -> Value {
        let status = self.lock_status(file);
        let mut out = vec![(flag.to_string().into(), Value::Bool(false))];
        match status.get("holder").and_then(|v| v.as_str()) {
            Some(holder) => {
                out.push(("holder".into(), Value::String(holder.into())));
                out.push(("reason".into(), Value::String(format!("{holder} holds the lock on {file}, not {agent}. Only the holder can change it."))));
            }
            None => out.push(("reason".into(), Value::String(format!("No active lock on {file}. It was never taken or has expired; acquire_file_lock to take it.")))),
        }
        Value::object(out)
    }

    pub(super) fn drop_expired_locks(&mut self) {
        let now = now_secs();
        let kept: Vec<Value> = self
            .store
            .array("file_locks")
            .into_iter()
            .filter(|l| l.get("expires_at").and_then(|v| v.as_f64()).unwrap_or(0.0) >= now)
            .collect();
        self.store.doc.insert("file_locks", Value::Array(kept));
    }

    pub(super) fn lock_status(&self, file: &str) -> Value {
        let now = now_secs();
        let lock = self.active_locks().into_iter().find(|l| {
            l.get("file_path")
                .and_then(|v| v.as_str())
                .is_some_and(|fp| self.lock_key_matches(fp, file))
        });
        let Some(lock) = lock else {
            return Value::object(vec![
                ("locked".into(), Value::Bool(false)),
                ("holder".into(), Value::Null),
                ("expires_at".into(), Value::Null),
                ("ttl_remaining".into(), Value::Null),
            ]);
        };
        let expires = lock
            .get("expires_at")
            .and_then(|v| v.as_f64())
            .unwrap_or(now);
        let ttl = crate::json::py_round((expires - now).max(0.0), 1);
        Value::object(vec![
            ("locked".into(), Value::Bool(true)),
            (
                "holder".into(),
                lock.get("agent_id").cloned().unwrap_or(Value::Null),
            ),
            (
                "acquired_at".into(),
                lock.get("acquired_at").cloned().unwrap_or(Value::Null),
            ),
            ("expires_at".into(), Value::Float(expires)),
            ("ttl_remaining".into(), Value::Float(ttl)),
            ("stale".into(), Value::Bool(ttl < 60.0)),
            (
                "purpose".into(),
                lock.get("purpose").cloned().unwrap_or(Value::Null),
            ),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advisory_lock_blocks_case_and_symlink_aliases_for_same_file() {
        let base = std::env::temp_dir().join(format!("chisel-lock-apfs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let real = base.join("real");
        fs::create_dir_all(real.join("src")).unwrap();
        fs::write(real.join("src/MyModule.rs"), "pub fn f() {}\n").unwrap();
        let store = base.join("store");
        let mut engine = Engine::open(&real, Some(&store)).unwrap();

        let acq1 = engine
            .file_lock_tool(
                "acquire_file_lock",
                &Value::object(vec![
                    ("file_path".into(), Value::String("src/MyModule.rs".into())),
                    ("agent_id".into(), Value::String("a1".into())),
                ]),
            )
            .unwrap();
        assert_eq!(acq1.get("acquired").and_then(|v| v.as_bool()), Some(true));

        #[cfg(unix)]
        {
            let link = base.join("link");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            let via_link = link.join("src/MyModule.rs");
            let acq_link = engine
                .file_lock_tool(
                    "acquire_file_lock",
                    &Value::object(vec![
                        (
                            "file_path".into(),
                            Value::String(via_link.to_string_lossy().into_owned()),
                        ),
                        ("agent_id".into(), Value::String("a2".into())),
                    ]),
                )
                .unwrap();
            assert_eq!(
                acq_link.get("acquired").and_then(|v| v.as_bool()),
                Some(false),
                "symlinked alias must be refused: {acq_link:?}"
            );
        }

        if cfg!(target_os = "macos") || real.join("src/mymodule.rs").exists() {
            let acq2 = engine
                .file_lock_tool(
                    "acquire_file_lock",
                    &Value::object(vec![
                        ("file_path".into(), Value::String("src/mymodule.rs".into())),
                        ("agent_id".into(), Value::String("a2".into())),
                    ]),
                )
                .unwrap();
            assert_eq!(
                acq2.get("acquired").and_then(|v| v.as_bool()),
                Some(false),
                "APFS case-variant lock must be refused: {acq2:?}"
            );
            assert_eq!(acq2.get("holder").and_then(|v| v.as_str()), Some("a1"));
        }

        let _ = fs::remove_dir_all(&base);
    }
}
