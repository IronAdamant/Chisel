---
name: chisel
description: Run Chisel test-impact analysis on any git project — which tests to run after a change, what's risky, what's untested. Use when the user asks to run chisel, find impacted tests, check risk or coverage gaps, or after a batch of code edits.
---

# Chisel — Test Impact Analysis for Agents

The binary is `chisel`, built from `src/` with `cargo build --release`. `chisel-mcp` is the same binary and starts stdio MCP. Oracle JSON is in `tests/fixtures/oracle`. Do not pip-install a package to get this binary.

Storage is the snapshot `.chisel/store`. `chisel migrate` copies test results from an old `chisel.db`. Other commands do not open it.

## Core loop

```bash
chisel --json analyze .
chisel --json diff-impact                 # after each edit: which tests to run
chisel --json diff-impact --since main    # committed work on a branch too
chisel --json diff-impact --worktree /abs/path/to/worktree
chisel --json suggest-tests src/calc.py
chisel --json triage
chisel --json update                      # rarely: read commands refresh the map after a commit
chisel run -- pytest tests/
```

Prefer MCP when `chisel-mcp` is connected (29 tools). The server speaks newline-delimited JSON and also Content-Length. HTTP `chisel serve` is `GET /health`, `GET /tools`, and `POST /call` only. It is not an MCP URL and it has no `/mcp` path.

Always pass `--json` on the CLI and branch on `status` before treating a payload as a list. `no_data`, `stale_db`, and `no_changes` exit 0. `error` and `git_error` exit 1. Usage errors exit 2.

A read after a commit refreshes the map first (`map_refreshed`). `map_age` in an answer means it came from a map behind HEAD (it says how far, and names the update job to wait for when one is catching up): run the job's wait, then ask again before trusting the test list.

## Status values

| Status | What to do |
|---|---|
| `no_data` | `analyze` ran and found no code here (a read tool analyses a new project itself) |
| `building` | First analysis still running: `job_status` with `job_id`, then the same call again |
| `stale_db` | `update`, or call again with `auto_update` true |
| `no_changes` | Nothing in the diff to impact |
| `no_edges` | No test edges yet. Check that test filenames match the discovery patterns |
| `git_error` | Git failed. Read `error`, `cwd`, and `project_dir` |
| `error` | Missing required argument or unknown shard. Read `message` |
| `running` | `analyze`/`update` with `waitSeconds` not done yet. Call `job_status` with `job_id` once: it waits until the job ends |
| `unsupported` | That call is not available. Read `message` |

`auto_update` runs inline only when at most 50 files changed (`auto_update_limit`) and no job is running. Otherwise the tool answers from the snapshot as it is, sets `auto_update_skip_reason` (`too_many_changed_files` or `background_job_running`) and `auto_update_job_id`: poll `job_status` with that id, then call again.

`diff_impact` rows come in tiers: `changed_test` (the test's own lines changed), then `direct`, `call_graph`, `sibling`, `co_change`. Within a tier, more changed units reached (`units`) and rarer ones rank higher. Guard tests come per test file in `guards`: `always_run` (an AGENTS.md `chisel: always-run <paths> -> <tests>` rule) or `reads_source` (a test that reads a changed folder; never the project root or a folder of several packages). The reply is `{"items", "guards", "run"}`: run the `run` commands. Past `limit` (default 50), `groups` summarise the rest per package with a command each.

## Flags that change results

- `working_tree` true re-reads the worktree. Leave it false to use the snapshot.
- `suggest_tests` requires `file_path`. `impact` requires `files`. A missing required argument is `status: "error"`, not an empty list.
- `CHISEL_PROJECT_DIR` and `CHISEL_STORAGE_DIR` apply when the CLI flags are absent. Without them the project is the git root of the working directory; outside a repository nothing is scanned and MCP calls need `project_dir` (an absolute path in a repository; any call may pass it).
- `CHISEL_INCLUDE_IGNORED=1` scans ignored files. Non-git projects are unfiltered.
- Shards: `CHISEL_SHARDS` or `.chisel/shards.toml`. One snapshot per shard. Unscoped reads aggregate. Unknown shard is `status: "error"`. Cross-shard test edges are overlaid from the parent snapshot. `flakiness_trend` is set when dated results span two of the last four weeks.
- Function churn and blame come from one batched `git log -p` stream; only files it cannot replay (dirty, untracked, diff-driver attributes) spawn `git log -L` or `git blame`.
- Above 2000 code files, file-level churn still runs and per-function churn does not (`unit_churn_skipped`).
- A no-op `update` sets `edge_rebuild_skipped` true and reads no history.
- `risk_map`/`triage` rows omit zero and empty fields. A refused lock returns the holder's `purpose` and expiry.
- `chisel run` records pytest and Jest and forwards the test process exit code. One snapshot flush for the whole run.
- `chisel watch` polls `git status` and runs `update` when the worktree changes. `--interval` is seconds. `--once` exits after one check.
- A custom parser is an executable named by `CHISEL_EXTRACTOR`, or by `.chisel/extensions.toml` when the process starts with `--allow-repo-extractor` or `CHISEL_ALLOW_REPO_EXTRACTOR=1`. `CHISEL_DEP_EXTRACTOR` or `dep_extractor` in that file supplies test dependencies. A tool argument cannot turn the repo file on. The path must stay inside the project. Its libraries stay outside this binary.
- `stats` returns counts. It does not embed every historical result.
- List tools apply a default limit and set `truncated` when the cap cuts the list.
- Suggestion `source` is one of `direct`, `co_change`, `import_graph`, `static_require`, `hybrid`, `fallback`, `working_tree`.
- Locks are advisory rows in the snapshot.

## When a repo is large

`start_job` with `kind` `analyze` or `update` returns `queued` and a real `job_id` before the work finishes. Call `job_status` once; it waits until the job ends (`waitSeconds: 0` reads progress). `cancel_job` is observed between files. Do not wait on a synchronous `analyze` of a monorepo inside an MCP timeout.
