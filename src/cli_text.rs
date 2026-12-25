//! Human-readable command output and per-command help.

use crate::json::{self, Value};

pub fn render(command: &str, result: &Value) -> Result<(), String> {
    match command {
        "impact" | "diff-impact" => print_list(
            result,
            "No impacted tests found.",
            if command == "impact" {
                "Impacted tests:"
            } else {
                "Impacted tests from diff:"
            },
            |item| {
                format!(
                    "{}  ({})",
                    item.get("test_id").and_then(|v| v.as_str()).unwrap_or(""),
                    item.get("reason").and_then(|v| v.as_str()).unwrap_or("")
                )
            },
        ),
        "suggest-tests" => render_suggest(result),
        "churn" => render_churn(result),
        "ownership" => print_list(result, "No ownership data.", "Ownership:", |item| {
            format!(
                "{}: {}",
                item.get("author").and_then(|v| v.as_str()).unwrap_or(""),
                scalar(item.get("percentage"))
            )
        }),
        "coupling" => render_coupling(result),
        "risk-map" => render_risk(result),
        "stale-tests" => print_list(result, "No stale tests found.", "Stale tests:", |item| {
            format!(
                "{}  ({})",
                item.get("test_id").and_then(|v| v.as_str()).unwrap_or(""),
                item.get("edge_type").and_then(|v| v.as_str()).unwrap_or("")
            )
        }),
        "history" => print_list(result, "No history found.", "History:", |item| {
            let hash = item.get("hash").and_then(|v| v.as_str()).unwrap_or("");
            let short = hash.get(..8).unwrap_or(hash);
            format!(
                "{short}  {}  {}  {}",
                scalar(item.get("date")),
                scalar(item.get("author")),
                scalar(item.get("message"))
            )
        }),
        "who-reviews" => print_list(
            result,
            "No reviewer suggestions.",
            "Suggested reviewers:",
            |item| {
                format!(
                    "{}: {}% ({} commits, {}d ago)",
                    scalar(item.get("author")),
                    scalar(item.get("percentage")),
                    scalar(item.get("recent_commits")),
                    scalar(item.get("days_since_last_commit"))
                )
            },
        ),
        "test-gaps" => print_list(
            result,
            "No untested code units found.",
            "Untested code units:",
            |item| {
                format!(
                    "{}:{} ({}, lines {}-{}, churn: {})",
                    scalar(item.get("file_path")),
                    scalar(item.get("name")),
                    scalar(item.get("unit_type")),
                    scalar(item.get("line_start")),
                    scalar(item.get("line_end")),
                    scalar(item.get("churn_score"))
                )
            },
        ),
        "record-result" => {
            let id = result.get("test_id").and_then(|v| v.as_str()).unwrap_or("");
            let passed = result
                .get("passed")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            println!(
                "Recorded: {id} — {}",
                if passed { "PASSED" } else { "FAILED" }
            );
        }
        "triage" => render_triage(result),
        "analyze" | "update" | "stats" | "start-job" | "job-status" | "cancel-job" => {
            let header = match command {
                "analyze" => "Analysis complete:",
                "update" => "Incremental update complete:",
                "stats" => "Chisel snapshot stats:",
                "start-job" => "Background job:",
                "job-status" => "Job status:",
                _ => "Cancel job:",
            };
            println!("{header}");
            if let Some(pairs) = result.as_object() {
                for (k, v) in pairs {
                    println!("  {}: {}", title_key(k), scalar(Some(v)));
                }
            }
        }
        "acquire-lock" | "release-lock" | "refresh-lock" | "check-lock" | "check-locks"
        | "list-locks" => render_lock(command, result),
        _ => println!("{}", json::to_string_pretty(result).map_err(|e| e.message)?),
    }
    Ok(())
}

fn render_suggest(result: &Value) {
    if let Some(pairs) = result.as_object() {
        if pairs.is_empty() {
            println!("No test suggestions.");
            return;
        }
        for (file, items) in pairs {
            println!("\n{file}:");
            if let Some(rows) = items.as_array() {
                for item in rows {
                    println!(
                        "  {}  (score: {})",
                        scalar(item.get("name")),
                        scalar(item.get("relevance"))
                    );
                }
            }
        }
        return;
    }
    print_list(result, "No test suggestions.", "Suggested tests:", |item| {
        format!(
            "{}  (score: {})",
            scalar(item.get("name")),
            scalar(item.get("relevance"))
        )
    });
}

fn render_churn(result: &Value) {
    let Some(rows) = result.as_array() else {
        println!("{}", json::to_string_pretty(result).unwrap_or_default());
        return;
    };
    if rows.is_empty() {
        println!("No churn data available.");
        return;
    }
    let file = rows
        .first()
        .and_then(|r| r.get("file_path"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    println!("Churn stats for {file}:");
    for item in rows {
        if let Some(pairs) = item.as_object() {
            for (k, v) in pairs {
                println!("  {k}: {}", scalar(Some(v)));
            }
            println!();
        }
    }
}

fn render_coupling(result: &Value) {
    let cc = result
        .get("co_change_partners")
        .and_then(|v| v.as_array())
        .map(|a| a.to_vec())
        .unwrap_or_default();
    let imp = result
        .get("import_partners")
        .and_then(|v| v.as_array())
        .map(|a| a.to_vec())
        .unwrap_or_default();
    if cc.is_empty() && imp.is_empty() {
        println!("No coupling data.");
        return;
    }
    if !cc.is_empty() {
        println!("Co-change partners:");
        for p in &cc {
            println!(
                "  {}  ({} co-commits)",
                scalar(p.get("file_b").or_else(|| p.get("file_a"))),
                scalar(p.get("co_commit_count"))
            );
        }
    }
    if !imp.is_empty() {
        println!("Import partners:");
        for p in &imp {
            println!("  {}", scalar(p.get("file")));
        }
    }
    if let Some(note) = result.get("note").and_then(|v| v.as_str()) {
        println!("{note}");
    }
}

fn render_risk(result: &Value) {
    let files = result.get("files").and_then(|v| v.as_array());
    let Some(files) = files else {
        println!("No risk data.");
        return;
    };
    if files.is_empty() {
        println!("No risk data.");
        return;
    }
    println!("Risk map:");
    for item in files {
        let locked = item
            .get("locked_by")
            .and_then(|v| v.as_str())
            .map(|a| format!("  locked by {a}"))
            .unwrap_or_default();
        println!(
            "  {}: {}{locked}",
            scalar(item.get("file_path")),
            scalar(item.get("risk_score"))
        );
    }
    if let Some(uniform) = result
        .get("_meta")
        .and_then(|m| m.get("uniform_components"))
        .and_then(|v| v.as_object())
    {
        if !uniform.is_empty() {
            println!("\nDiagnostics (uniform components — not differentiating):");
            for (comp, info) in uniform {
                println!(
                    "  {comp}: {}",
                    info.get("reason").and_then(|v| v.as_str()).unwrap_or("")
                );
            }
        }
    }
    if let Some(cycles) = result
        .get("_meta")
        .and_then(|m| m.get("cycles"))
        .and_then(|v| v.as_array())
    {
        if !cycles.is_empty() {
            println!("\nImport cycles:");
            for cycle in cycles {
                let files = cycle
                    .get("files")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                println!("  {files}");
            }
        }
    }
}

fn render_triage(result: &Value) {
    let Some(summary) = result.get("summary") else {
        println!("{}", json::to_string_pretty(result).unwrap_or_default());
        return;
    };
    println!("Triage ({} files):", scalar(summary.get("files_triaged")));
    println!("\nTop risk files:");
    if let Some(rows) = result.get("top_risk_files").and_then(|v| v.as_array()) {
        for row in rows {
            println!(
                "  {}: {}",
                scalar(row.get("file_path")),
                scalar(row.get("risk_score"))
            );
        }
    }
    if let Some(gaps) = result.get("test_gaps").and_then(|v| v.as_array()) {
        if gaps.is_empty() {
            println!("\nNo test gaps in triaged files.");
        } else {
            println!("\nTest gaps ({}):", scalar(summary.get("total_test_gaps")));
            for gap in gaps {
                println!(
                    "  {}:{} ({})",
                    scalar(gap.get("file_path")),
                    scalar(gap.get("name")),
                    scalar(gap.get("unit_type"))
                );
            }
        }
    }
    if let Some(stale) = result.get("stale_tests").and_then(|v| v.as_array()) {
        if stale.is_empty() {
            println!("\nNo stale tests found.");
        } else {
            println!(
                "\nStale tests ({}):",
                scalar(summary.get("total_stale_tests"))
            );
            for row in stale {
                println!(
                    "  {}  ({})",
                    scalar(row.get("test_id")),
                    scalar(row.get("edge_type"))
                );
            }
        }
    }
}

fn render_lock(command: &str, result: &Value) {
    match command {
        "list-locks" => {
            let locks = result
                .get("locks")
                .and_then(|v| v.as_array())
                .map(|a| a.to_vec())
                .unwrap_or_default();
            if locks.is_empty() {
                println!("No active locks");
            } else {
                println!("{} active lock(s):", scalar(result.get("total")));
                for lock in locks {
                    let stale = if lock
                        .get("ttl_remaining")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0)
                        < 60.0
                    {
                        " (STALE)"
                    } else {
                        ""
                    };
                    println!(
                        "  {}: {} ({}s remaining){stale}",
                        scalar(lock.get("file_path")),
                        scalar(lock.get("agent_id")),
                        scalar(lock.get("ttl_remaining"))
                    );
                }
            }
        }
        "check-locks" => {
            let conflicts = result
                .get("conflicts")
                .and_then(|v| v.as_array())
                .map(|a| a.to_vec())
                .unwrap_or_default();
            if conflicts.is_empty() {
                println!(
                    "No locks on {} checked file(s)",
                    scalar(result.get("checked"))
                );
            } else {
                println!("{} lock(s) found:", conflicts.len());
                for row in conflicts {
                    println!(
                        "  {}: {}",
                        scalar(row.get("file_path")),
                        scalar(row.get("holder"))
                    );
                }
            }
        }
        "check-lock" => {
            if result.get("locked").and_then(|v| v.as_bool()) == Some(true) {
                println!("Locked");
                println!("Holder:   {}", scalar(result.get("holder")));
                println!("TTL rem:  {}s", scalar(result.get("ttl_remaining")));
                println!("Stale:    {}", scalar(result.get("stale")));
            } else {
                println!("Unlocked");
            }
        }
        _ => {
            println!("{}", json::to_string_pretty(result).unwrap_or_default());
        }
    }
}

fn print_list(result: &Value, empty: &str, header: &str, line: impl Fn(&Value) -> String) {
    let Some(rows) = result.as_array() else {
        println!("{}", json::to_string_pretty(result).unwrap_or_default());
        return;
    };
    if rows.is_empty() {
        println!("{empty}");
        return;
    }
    println!("{header}");
    for item in rows {
        println!("  {}", line(item));
    }
}

fn scalar(v: Option<&Value>) -> String {
    match v {
        Some(Value::Int(i)) => i.to_string(),
        Some(Value::Float(f)) => f.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => "null".into(),
        Some(other) => json::to_string(other).unwrap_or_else(|_| "…".into()),
    }
}

pub fn title_key(key: &str) -> String {
    key.split('_')
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                None => String::new(),
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Every subcommand: name, usage line, what it does. `chisel --help` lists the names and
/// `chisel <command> --help` (or `chisel help <command>`) prints the entry.
pub const COMMANDS: &[(&str, &str, &str)] = &[
    ("analyze", "analyze [DIR] [--force] [--shard NAME] [--worktree PATH]", "Scan the project and write .chisel/store. With --worktree, rebuild that worktree's overlay instead."),
    ("update", "update [--shard NAME] [--worktree PATH]", "Recompute changed files and new commits (read commands already do this after a commit). A no-op\n  reports code units found as 0."),
    ("diff-impact", "diff-impact [--since REF | --ref REF] [--worktree PATH] [--depth 1|2|3] [--working-tree] [--auto-update [--auto-update-limit N] | --no-auto-update] [--limit N] [--verbose]", "Which tests to run after editing. Default: uncommitted changes on main; on a branch or a detached\n  worktree, everything since the merge-base with main. --since REF scores every change from the\n  merge-base of REF and HEAD to the working tree, committed or not. --ref REF diffs against REF itself.\n  --worktree PATH answers for that git worktree from this checkout's snapshot.\n  Tests whose own lines changed come first, then tests ranked by how many changed units they reach\n  and how rare each is. `guards` lists AGENTS.md always-run rules and tests that read a changed\n  path, per test file. `run` holds narrow commands; past --limit (50) the rest is in `groups`.\n  `suppressions` lists newly added test skips, bare allows, lint comments, hook bypasses and\n  secret-scan allows (`allows_with_reason` lists Rust allows with reason separately). --verbose adds\n  `verification_contract` and `tool_ledger`.\n  Changed files missing from the snapshot are indexed first when the diff has at most 50 code files\n  (`auto_updated` names them); --no-auto-update answers stale_db instead."),
    ("impact", "impact FILE... [--functions NAME...] [--depth 1|2|3] [--worktree PATH]", "Tests that reach the named files, optionally limited to those functions."),
    ("suggest-tests", "suggest-tests FILE | --directory DIR [--fallback] [--working-tree] [--auto-update] [--worktree PATH]", "Rank tests for one file, or return a map for every code file under a directory."),
    ("churn", "churn FILE [--unit NAME] [--worktree PATH]", "File-level churn, or one unit row with insertions and last changed."),
    ("ownership", "ownership FILE [--worktree PATH]", "Blame share for a file."),
    ("coupling", "coupling FILE [--min-count N] [--working-tree] [--worktree PATH] | coupling --branches [A,B,...]", "Co-change partners. --working-tree scans an untracked file on disk. --branches: the files two or\n  more live branches change since their merge-base with main (every local branch, or the ones named)."),
    ("history", "history FILE [--limit N] [--worktree PATH]", "Commits that touched a file, newest first."),
    ("who-reviews", "who-reviews FILE [--worktree PATH]", "Active maintainers of a file from recent commits."),
    ("risk-map", "risk-map [DIR] [--no-exclude-tests] [--proximity|--no-proximity] [--coverage-mode unit|line] [--worktree PATH]", "Risk scores. DIR limits the files. Cycles and locks are included when present."),
    ("test-gaps", "test-gaps [FILE] [--directory DIR] [--no-exclude-tests] [--worktree PATH]", "Untested units. A file argument or --directory limits the scope."),
    ("triage", "triage [DIR] [--top-n N] [--no-exclude-tests] [--worktree PATH]", "Top risk files plus their gaps and stale tests."),
    ("stale-tests", "stale-tests [--worktree PATH]", "Tests whose edges point at code that is gone. Returns a list when edges exist."),
    ("stats", "stats [--not-passed-since REF] [--not-run-on OS] [--limit N] [--worktree PATH]", "Counts, including co_change_query_min as a number and the shadow graph. --not-passed-since REF\n  lists tests with no recorded pass on a commit containing REF; --not-run-on OS (windows, linux,\n  macos) lists tests with no result recorded there."),
    ("record-result", "record-result TEST_ID (--passed|--failed) [--duration MS] [--message TEXT] [--platform OS]", "Store a result. Duration feeds the instability variance. --message keeps a failure's own words\n  (300 characters); --platform defaults to this OS. A failure after passes says first_failure_after."),
    ("run", "run [--strict-skips] -- COMMAND...", "Run tests, stream their output, record results, and log issues for failures. Green suites with\n  skipped tests exit 0 and report skipped names; pass --strict-skips to fail on any skip."),
    ("capture", "capture [--hook] [--command CMD] [--strict-skips] < OUTPUT", "Read test output (cargo, pytest, jest, vitest, go, node:test), record results and issues.\n  Prints one line only for new, reopened or fixed issues; always exits 0 in text/--hook mode.\n  With --json, exits 1 on test failures, 0 tests executed, or (with --strict-skips) skipped tests."),
    ("issues", "issues [--all] [--since 30m|12h|7d|YYYY-MM-DD] [--limit N] [--brief]", "Captured test failures, newest first. --brief prints at most two lines, for a SessionStart hook."),
    ("issue", "issue ID", "One issue: error, location, suspects, occurrences, excerpt, fix."),
    ("trace", "trace FILE [--unit NAME]", "Issues where the file or function was a suspect, the test, the failure site, or fixed."),
    ("hook-install", "hook-install [--write]", "Print Claude Code hooks for capture and the SessionStart summary. --write merges them into\n  .claude/settings.local.json with this binary's path."),
    ("start-job", "start-job analyze|update [DIR] [--force] [--shard NAME]", "Run analyze or update as a job and print its final status (the CLI waits; over MCP it returns at once)."),
    ("job-status", "job-status JOB_ID", "State of a job: queued, running, completed, failed, cancelled or not_found, with a summary."),
    ("cancel-job", "cancel-job JOB_ID", "Ask a running job to stop between files."),
    ("optimize-storage", "optimize-storage", "Rewrite the snapshot without expired locks."),
    ("acquire-lock", "acquire-lock FILE [AGENT_ID] [--agent-id ID] [--ttl SECS] [--purpose TEXT]", "Claim a file before editing (advisory). A refusal names the holder and its purpose."),
    ("release-lock", "release-lock FILE [AGENT_ID] [--agent-id ID]", "Release your lock on a file."),
    ("refresh-lock", "refresh-lock FILE [AGENT_ID] [--agent-id ID] [--ttl SECS]", "Extend your lock while you are still editing."),
    ("check-lock", "check-lock FILE", "Who holds the lock on a file, why, and until when."),
    ("check-locks", "check-locks FILE...", "Lock conflicts for several files at once."),
    ("list-locks", "list-locks [--agent-id ID]", "Active advisory locks, optionally for one agent."),
    ("watch", "watch [--once] [--interval SECS]", "Run update when the worktree changes."),
    ("serve", "serve [--host HOST] [--port PORT]", "HTTP JSON API. Not an MCP URL."),
    ("serve-mcp", "serve-mcp", "Stdio MCP. Accepts newline-delimited JSON and Content-Length framing. Inside a linked git worktree\n  (no --project-dir) it answers for that worktree from the main checkout's snapshot. With no\n  CHISEL_PROJECT_DIR or --project-dir the project is the git root of the working directory; outside\n  a repository every call must pass project_dir. analyze and update block until done (waitSeconds\n  for an early job_id); job_status waits until a job ends."),
    ("ready", "ready [--json]", "Can Chisel answer here now? One line: ready, state (ready, empty, missing, building, damaged),\n  counts, behind_commits and analysed_at. Reads counters only; exits 0."),
    ("warning-ceiling", "warning-ceiling [--scope NAME] [--count N] [--json]", "Monotonic warning burn-down gate: initializes ceiling if absent, ratchets down on reduction,\n  and exits 1 when observed warnings exceed the prior ceiling (reads stdin if --count omitted)."),
    ("warm", "warm [--wait-ms N] [--force] [--json]", "Fast incremental pre-warm (update if snapshot exists, analyze if new); respects --wait-ms."),
    ("suppress-scan", "suppress-scan [--corpus] [--json]", "Law G1 whole-corpus pre-AST raw UTF-8 suppression scan over Law G4 file union + signed allowlist."),
    ("runner-gate", "runner-gate [--staged | --corpus] [--write-receipt PATH] [--json]", "Law G1/G4 canonical runner gate banning default-off offline audit toggles, CLI waivers, and shadow-copy patches."),
    ("verify-citation", "verify-citation (--citation SPEC | --test FILE::SYM --target FILE::SYM) [--receipt PATH] [--write-receipt PATH] [--json]", "Law G5 3-link conjunctive proof-citation verifier writing git-tree-stamped receipts for Adsertio."),
    ("bijection-diff", "bijection-diff --ref PATH --target PATH [--normalize-names] [--json]", "Law G5 1-to-1 constant, enum discriminant, default initializer, and state-reset bijection checker."),
    ("check-presence", "check-presence --files PATH... --require EXPR... [--mode code-only|code-and-strings] [--json]", "Law G6 comment-and-string-stripped positive presence checker reporting ignored decoys."),
    ("help", "help [COMMAND]", "The command list, or one command's flags."),
];

/// `mcp` is an alias of `serve-mcp`.
pub fn command_entry(command: &str) -> Option<&'static (&'static str, &'static str, &'static str)> {
    let name = if command == "mcp" {
        "serve-mcp"
    } else {
        command
    };
    COMMANDS.iter().find(|(n, _, _)| *n == name)
}

/// Prints one command's help. `false` (and a pointer to the list) for an unknown command.
pub fn command_help(command: &str) -> bool {
    match command_entry(command) {
        Some((_, usage, what)) => {
            println!("chisel {usage}\n  {what}");
            println!("Global flags: --json, --project-dir DIR, --storage-dir DIR. With --json, branch on `status`.");
            true
        }
        None => {
            println!("Unknown command '{command}'. Run `chisel --help` for the command list.");
            false
        }
    }
}
