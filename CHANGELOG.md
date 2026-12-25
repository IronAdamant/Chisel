# Changelog

All notable changes to Chisel are documented in this file.

Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
This project uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased] - 2026-12-26

### Added
- **Risk-Tier Contracts (`R0..R3`) & Runner-Gate Provenance (`src/risk_contract.rs`, `src/cli_gates.rs`):** Aligned `critic_blocking_scope` contract schemas (`R0`–`R3`) with `Mem-Harness`, wired `Limes` TCB elevation to `R2`, added `runner-gate.json` provenance metadata, 5-state `health` in `ready --json`, per-call `project_root`, and compact-by-default MCP output.
- **Embedded `Velum v0.3.6` subset (`src/velum/`, 10 files, `stamp=b9559775...`):** Synced verbatim `git_union.rs`, `git_config.rs`, and sibling modules verified via `velum embed-check src/velum`.

### Security & Hardening (QA Passes #1/#2, Combined Suites #1/#2, Meta-Reviews #1/#2)
- **MCP Framing & DoS Guards (`src/mcp_frame.rs`, `src/mcp.rs`):** Aligned max line and `Content-Length` frame cap to `4 MiB` with `8 KiB` prefix retention extracting top-level primitive `"id"` for `-32600` responses, matched `Content-Length` vs. newline reply framing, capped `Content-Length` skip body (`16 MiB`) with immediate fatal `-32600` above cap, and rejected non-primitive `id` with `-32600` + `"id": null`.
- **Law G4 & Trusted OS Git (`src/os_trust.rs`):** Enforced fail-closed in-repo symlink / Windows NTFS junction accounting, case-insensitive `GIT_*` env scrubbing, trusted OS `git` binary pinning, and pure-Rust local-first Windows `core.autocrlf` (`310` tests).

## [0.29.0]: 2026-12-18

### Added

- **Syntax-aware diff suppression guard (`src/suppress/`):** Replaces raw substring matching with a syntax-aware scanner across Rust, Python, JS/TS, Go, JVM, C/C++, and scripts. Reports only what the diff adds (ignoring edits on lines that already carried the marker, re-indented blocks, and moved test attributes; ignoring strings, comments, and prose). Iterator `.skip(`, `skip_while`, and `step_by` never appear. `suppressions` entries use `{file, line, kind, text}` (`kind` in `test_skip`, `lint_allow`, `lint_comment`, `hook_bypass`, `secret_scan_allow`); Rust `#[allow(...)]` / `#[expect(...)]` with `reason = "..."` are listed separately in `allows_with_reason` (capped at 20 with `allows_with_reason_total` when larger).
- **Checkout and staleness metadata:** `diff_impact` always reports `checkout`, `base_ref`, and `head`. Answers served from a map behind HEAD (and `chisel ready --json`) now emit structured `behind_commits` and `analysed_at` (ISO-8601 UTC) alongside `map_age` and `auto_update_job_id`.
- **Skipped-test reporting and `--strict-skips` (`src/test_output.rs`, `src/run_cmd.rs`, `src/capture.rs`):** Collects skipped/ignored test names across all 6 runners into `skipped_tests` (up to 10 names, plus `skipped_more` when more were skipped). Green runs with skipped tests now exit 0 by default; pass `--strict-skips` to fail on any skip.
- **`diff_impact` `verbose` flag (`--verbose` / `verbose: true`):** Moves `verification_contract` and `tool_ledger` out of the default `diff_impact` reply to keep default answers compact and deduplicated; passing `verbose: true` restores them. Recorded MCP golden `tests/fixtures/mcp/default.jsonl` updated for the new `verbose` parameter and updated `diff_impact` description.

### Fixed

- **The map follows HEAD across linked-worktree sessions (`src/engine/fresh.rs`, `src/engine/overlay.rs`, `src/engine/query.rs`):** Read calls naming `worktree_root` now also bring main's snapshot up to date (inline when cheap, else as a background `update` job) instead of leaving main behind and forcing every worktree overlay to re-index the full backlog. Also eliminated O(N^2) edge/churn/unit scans in `analyze_subset` for faster large-distance refreshes, and shortened default MCP refresh wait to 8 s so large catch-ups fall back promptly to a background job instead of stalling the call.
- **Truthful `risk_tier` and real `required_oracles` (`src/risk_tier.rs`):** Removed false-positive R2 path tokens (`token`, `tokens`, `lock`, `locks`, `sign`, `sigillum`, `wire`, `proto`), downgraded import-cycle membership from R2 to R1, removed non-tool `diff_suppression_guard` from `required_oracles`, eliminated duplicated `risk_tier`/`elevation_reasons` inside `verification_contract`, and replaced private jargon (`enforce_zero_silent_p2`, `#107`, `denominator honesty`) with plain names (`sanitizers_required`, `gate_redteam_required`, `block_on_medium_findings`, `max_fix_rounds`).

### Changed

- **Embedded Velum core SHA-256 (`src/velum/crypto.rs`, `src/hash.rs`, `tests/velum_copy.rs`):** Replaced the local SHA-256 implementation in `src/hash.rs` with the verbatim embedded Velum core `crypto.rs` subset, verified by `velum embed-check` and `tests/velum_copy.rs`.

### Removed

- **Legacy SQLite importer (`src/sqlite_import.rs`, `chisel migrate`, `tests/fixtures/legacy/chisel.sqlite`):** Removed the one-shot importer for pre-Rust SQLite `chisel.db` stores. Test results already in `.chisel/store` are unaffected; migrating from an old pre-Rust `chisel.db` is no longer supported.

## [0.28.0]: 2026-12-14

Section 2 evolution (clean-room std-only Rust, zero third-party crates):

### Added

- **Contract 5 deterministic blast-radius risk tiers (`src/risk_tier.rs`):** `diff_impact`, `risk_map`, and `triage` emit `risk_tier` (`R0`/`R1`/`R2`), `elevation_reasons`, and `verification_contract` (`required_oracles` + `critic_blocking_scope`), combining 6-signal quantitative risk scores with deterministic path/secret-config (`.gitleaks.toml`, `.gitleaksignore`, auth/gate paths), import-cycle, public-API-with-callers, and diff-content rules.
- **Contract 1 5-state `tool_ledger`, diff-scoped suppression guard, and monotonic warning ceilings (`src/gate_checks.rs`):** Emits uniform `{tool, status, evidence}` entries (`PASS`, `FAIL`, `NOT_INSTALLED`, `UNSUPPORTED_ENV`, `NOT_RUN`), scans added diff lines for newly introduced bypass directives (`suppressions[]` + `diff_suppression_guard` ledger status), and adds `chisel warning-ceiling --scope NAME [--count N] [--json]` for monotonic legacy warning burn-down.
- **Contract 4 5-way failure taxonomy & deterministic `next_role` routing (`src/engine/issues.rs`):** Classifies captured and recorded failures into `deterministic_regression`, `intermittent_flake`, `mutation_survivor`, `slo_regression`, or `harness_or_fixture_defect` with deterministic `next_role` (`builder`, `runner`, `debugger`, `coordinator`, `human`), emitted on `issues` (including `all=false`) and `issue`.
- **IDEA-12 Control 2 denominator honesty (`src/test_output.rs`, `src/run_cmd.rs`):** Parses `executed`, `passed`, `failed`, and `skipped` across 6 runners (cargo test, pytest, Jest, Vitest, go test, node:test) and fails closed on zero executed tests or unexpected skips.
- **Polyglot cross-file transitive callers (`src/engine/callers.rs`, `src/engine/polyglot_callers.rs`):** Extends `diff_impact` caller-graph resolution across Python, TypeScript/JavaScript, and Go alongside Rust and C/C++.
- **AGY host integration & `GEMINI.md` fallback (`src/capture.rs`, `src/tool_groups.rs`):** `chisel capture --hook` parses Antigravity (AGY) camelCase `PostToolUse` payloads with `transcript.jsonl`/`transcript_full.jsonl` fallback; `chisel hook-install --host agy [--write]` installs into `.agents/hooks.json`; `agent-tools` group config falls back to `GEMINI.md` when `AGENTS.md` is absent.

### Fixed

- **Read-only Git lock hygiene (`src/git.rs`):** Every read-only `git` subprocess passes `--no-optional-locks` and `GIT_OPTIONAL_LOCKS=0` so concurrent reads never contend on `.git/index.lock`.
- **Documentation & catalog parity (`tests/risk_tier_and_gates.rs`):** Refreshed `README.md` and `AGENTS.md` with exact live counts (`29` MCP tools, `6` groups, `22` read-only, `21` Mem-Harness exposed) and automated parity + single-package lockfile checks.

## [0.27.0]: 2026-12-11

From two days of a wave of agents on a large Rust workspace behind Mem-Harness: every session brief said "chisel: ready (stale) ... analysed at 59b79140e6, HEAD is <later>", and the map fell about 160 commits behind, because bringing it up to date was a manual `update` that nobody called under load. The lead stopped trusting it and used it once. The harm is to a weaker model: `diff_impact` names the tests for a change from the old map, the model runs only those and reports a pass.

### Fixed

- **The map follows HEAD by itself.** A read tool (`diff_impact`, `suggest_tests`, `impact`, `test_gaps`, `risk_map`, `stale_tests`, `triage`, `stats`, `churn`, `ownership`, `coupling`, `history`, `who_reviews`, `trace`) on a snapshot analysed at an older commit first runs the incremental `update` and then answers; the reply says so in `map_refreshed`: "the map was analysed at 7439fabbfc, HEAD 3816961f3e, 160 commits behind; brought up to date in 4310 ms (25 files re-indexed, 160 commits read)". The CLI and HTTP server refresh inline. Over MCP the refresh is an `update` job waited for up to 90 s (`CHISEL_MCP_WAIT_SECS`, as for a first analysis); a job still running then leaves the answer to the old map, which says so (below), and `auto_update_job_id` and `next_steps` name the job to wait for. A current map costs one read of `.git/HEAD` and adds nothing to the reply. Measured on a `--depth 300` clone of that workspace (846 code files, 24,763 code units, 3,664 test units, 36,191 edges; a 14.7 MB snapshot), release build on Windows, a map analysed 1, 15, 26 and 160 commits behind HEAD, two runs each, on a machine busy with other builds: the refresh took 0.7 to 0.9 s, 1.7 to 2.0 s, 1.5 to 1.8 s and 4.3 to 5.4 s from the CLI, and 1.9 to 2.1 s, 2.8 to 2.9 s, 2.5 to 6.6 s and 5.1 to 7.4 s over MCP (the job reads the snapshot again). The next call on the current map took 1 to 7 ms over MCP. Most of a large catch-up is re-linking the tests of the changed files (32 test files for the 160-commit case), the same work `update` always did.
- **Every answer from a map behind HEAD says how far behind, in the answer.** `map_age`, one string: "analysed at 59b79140e6, HEAD 1a2b3c4d5e, 160 commits behind; update job job-... is catching up, this answer is from the old map. Call chisel_job_status with job_id ... (it waits until the job ends), then chisel_suggest_tests again." Also given with `auto_update: false` ("not refreshed (auto_update false)") and when the refresh failed (with its cause). The CLI's text output prints it as the first line, `Map: ...`.
- **`update` records the HEAD it brought the map to.** It never did: only `analyze` wrote `analyzed_head`, so after any number of `update` calls `ready` still said `stale` with the HEAD of the last full analysis. That is part of why the brief's line never cleared.
- **`update` reads every commit the map has not seen.** It asked git for the commits since the date of the newest one it held (`--since`), which drops a merged branch's commits made before main's last one: on a clone of the workspace above, a map 160 commits behind read 143 of them (15 behind: 11; 26 behind: 12), so churn, co-change, `history` and `who_reviews` missed every lane's work merged later. It now reads `analyzed_head..HEAD` (one `git log`), and by date only for a snapshot without a recorded head or one whose commit git no longer has.
- **A read scoped to one folder no longer shrinks the map.** `risk_map`, `test_gaps` or `triage` with `directory` and `auto_update: true` ran the refresh scoped to that folder, which dropped every other file from the snapshot. In a worktree it was worse: the overlay kept the folder of the last call, so after `risk_map {"directory":"src","worktree_root":...}` the next `suggest_tests` in that worktree named no test at all. Refreshes before a read are now always of the whole map.

### Changed

- **`chisel ready --json` calls a map behind HEAD `ready`** (`ready: true`, `fix: null`): the summary ends "analysed at 59b79140e6, HEAD 1a2b3c4d5e, 160 commits behind, the next read call brings it up to date" (one `git rev-list --count`, only when HEAD has moved). An `update` job running is `ready` too ("update job ... is bringing it up to HEAD, answers until then say how far behind they are"); an `analyze` job stays `building`. `stale` is no longer given. The JSON keys are unchanged, so an older Mem-Harness reads it as it is. As Wikifier 5.8.0 did for its map.
- `update`'s and `analyze`'s descriptions say read calls bring the map up to HEAD; `auto_update` on `risk_map`, `test_gaps` and `triage` says `false` also skips the refresh after a commit. The `initialize` instructions say it in one clause, naming `map_refreshed` and `map_age`. The golden `tests/fixtures/mcp/default.jsonl` changes for these texts only.
- `CHISEL_JOB_PACE_MS` (a test hook) paces an `update` job as it paced an `analyze` job.

### Checked

- **A lane's worktree on a branch that adds a test, changes a function and deletes one**, while main's map is a commit behind: `diff_impact` with `worktree_root` names the new test and the tests of the changed function and of its caller, not the deleted function's test, and carries no `map_age`: the overlay is refreshed to the worktree's own HEAD on every call (a second lane commit is followed at once). main's age is not reported in a worktree's answer; main's map is refreshed by main's own calls. The test is `a_lane_worktree_is_answered_at_its_own_head_while_mains_map_is_behind`.

### Upgrading

Nothing to do. Snapshots of 0.26.0 are read as they are; the first read call after a commit brings them up to date and records the head. Agents and hooks that called `update` after each commit can stop; the call still works. A reader of `ready --json` that treated `stale` as "call update" sees `ready` instead, with the distance in the summary. Sharded snapshots (`CHISEL_SHARDS`) are not refreshed by read calls yet: call `update` there as before.

## [0.26.0]: 2026-11-29

From two days of Chisel 0.24.0 behind Mem-Harness on a large Rust workspace, with about sixty agents. The harness moved the snapshot outside the project (`CHISEL_STORAGE_DIR`), so Chisel started empty, and every tool answered as if the project had no tests (`stats`: every count 0). `analyze` then advised `start_job`, which the harness had switched off. The lead wrote every agent's test list by hand, and each finisher reported "seen failing once" in prose.

### Fixed

- **An empty snapshot never answers like a real one, and needs no set-up.** A read tool (`diff_impact`, `suggest_tests`, `impact`, `test_gaps`, `risk_map`, `stale_tests`, `triage`, `stats`, `churn`, `ownership`, `coupling`, `history`, `who_reviews`, `trace`) on a project never analysed analyses it first, then answers; `analyzed_first` says so once ("Chisel had no snapshot of this project, so this call analysed it first (847 code files, ..., 25 s)"). The CLI analyses inline. Over MCP the analysis runs as a job and the call waits up to 90 s (`CHISEL_MCP_WAIT_SECS` when set); still running then, the reply is `status: "building"` with `isError`, the `job_id` and a `summary` naming the call to make. On that workspace a first analysis took 25 s, so the first call answers. `no_data` now only means "analysed, and no code file Chisel reads is here".
- **Errors and not-ready answers are `isError` over MCP**: `error`, `git_error`, `no_data`, `building`, an unknown job (`not_found`) and a failed job.
- **No hint names a switched-off tool.** The "use start_job with kind='analyze'" hint is gone (analyze and update no longer need it). `job_status` and `cancel_job` moved to `core`, because any reply can carry a `job_id`; `maintenance` keeps `start_job` and `optimize_storage`. `next_steps` drops steps whose tool is hidden, the eval warning names `risk_map` only when it is on, and the `initialize` instructions mention `issues` only when that group is on. `tests/round3.rs` switches off every other group and walks every hint, summary, message and step of a dozen calls.
- **Tools are named as the agent sees them.** With `MEM_HARNESS_TOOL_PREFIX` set (Mem-Harness: `chisel_`), hints, summaries, messages and `next_steps` say `chisel_job_status`, not `job_status`. With `MEM_HARNESS=1` the instructions leave out standalone advice (`project_dir`, storage, `serve-mcp`, the groups line).
- **A job's progress no longer rewrites the snapshot once per file.** It is kept in memory for `job_status`; the snapshot is written when the job starts and ends.

### Changed

- **`analyze` and `update` block until done over MCP** and return the result: the host moves a long call to the background and tells the agent when it returns. `waitSeconds` asks for an early answer: `status: "running"` (or `queued`) with `job_id`, `progress_pct` and a `summary`. `CHISEL_MCP_WAIT_SECS`, when set, still caps the wait (it was the default 25 s; such a reply was `auto_queued`, now `running`). `auto_queued` remains only for the HTTP server's forced analyze.
- **`job_status` takes `waitSeconds`** and by default waits until the job ends (its time limit plus a minute); `waitSeconds: 0` reads progress at once. Every job answer has top-level `status` (`queued`, `running`, `completed`, `failed`, `cancelled`, `not_found`) and a one-line `summary` ("analyze completed: 847 code files, ..."; a failure names its cause and the next call). An unknown job was `status: "error"`; it is `not_found`.
- **A job has a time limit**: `CHISEL_JOB_TIME_LIMIT_SECS` (default 21600, six hours). Past it the job stops between files and ends `failed`, naming the limit. Jobs are threads of the server and start no process of their own.

### Added

- **`chisel ready [--json]`**: one line, `{"tool":"chisel","version","ready","state","summary","fix"}`, `state` one of `ready`, `stale` (analysed at an older HEAD; still answers, `fix` update), `empty`, `missing`, `building`, `damaged`. It reads `counts.json`, which every save now writes beside the snapshot, and the `.git` files; it scans no tree, takes no lock, creates nothing and exits 0. `fix` is `chisel analyze`, or `chisel_analyze` behind the harness.
- **`annotations.readOnlyHint`** in `tools/list` on every tool that changes nothing outside Chisel's rebuildable snapshot: the readers, `analyze`, `update`, `job_status`, the lock checks and `issues`/`issue`/`trace`. Not on `record_result`, `start_job`, `cancel_job`, `optimize_storage` or the lock writers.
- **A recorded result is evidence.** `record_result`'s reply carries `evidence`, `chisel:.chisel/store#test:<id>`, which `adsertio_claim` takes as it is (the path stays logical wherever `CHISEL_STORAGE_DIR` puts the snapshot), and for a result in git `tree` and `dirty`. Every result row now keeps `tree`, a failure's too. `record_result` takes `worktree_root`: the worktree the test ran in, whose HEAD and tree are recorded (the result still goes to this project's snapshot).
- **A recorded failure is an issue made by the run.** `record_result` with `passed: false` opens an issue (suspects included) or counts on the open one, as the capture hook does for a run, and the reply says which (`issue`, `issue_status`: `opened`, `open`, `reopened`); a pass closes the test's open issue (`closed`). Issues keep `last_tree`; one closed by a pass on the tree it last failed on, or with no code change, is `flaky`, and `issues` lists the flaky ones of the last 7 days (or `since`) under `flaky`, so "seen failing once" is not lost when the test passes.
- **`diff_impact` says which reached tests have not run on this tree.** Once any result names a tree, the reply adds `tested_on_tree` (`{tree, passed, failed}` among the reached tests, guards included) and `not_run_on_tree` (reached tests with no result on the working tree as it is now, 30 at most; `not_run_on_tree_total` past that). Its description now leads with "Which tests do I need to run for what I just changed?". On that workspace, `diff_impact ref=HEAD~1` answers with `run` commands such as `cargo test -p <crate> --lib -- <names>`.
- **Behind Mem-Harness the working directory is the project** (`MEM_HARNESS=1`), even outside git; without the harness a folder outside git still needs `CHISEL_PROJECT_DIR`.

### Checked

- **Worktree overlays with a function added and one deleted** (report 3.10): a branch in a real `git worktree` that deletes `perimeter` with its test and adds `diagonal` with a new one. `diff_impact` and `suggest_tests` with `worktree_root` name the new test, not the deleted one, and leave untouched files' tests out; main's own answer is unchanged. No code change was needed; the test is `a_worktree_branch_with_a_function_added_and_one_deleted`.

`tools/list` is about 1.6 KB larger (`waitSeconds`, `annotations`, `worktree_root` on `record_result`, longer descriptions for jobs and results).

## [0.25.0]: 2026-11-26

From an A/B run (MiniSQL, 2026-11-21): `serve-mcp` with `"env": {}` started in a folder of about 50 repositories that is not itself one, indexed all of it as one project, and `analyze` hung for the client's 30-minute timeout twice, after which the server disconnected. `diff_impact` also suggested `pytest` for a unittest project with no pytest installed, and answered `stale_db` until `update` was run by hand.

### Fixed

- **The project is the git root, never a folder of repositories.** With no `CHISEL_PROJECT_DIR` and no `--project-dir`, the project is the git root of the working directory (started in `repo/src`, it is `repo`). Outside any git repository nothing is scanned: the MCP server starts, says so in its `initialize` instructions, and answers every call that names no `project_dir` at once with `status: "error"` naming `CHISEL_PROJECT_DIR` and `project_dir`. The CLI exits 1 with the same message (`capture` and `hook-install` excepted), and `chisel serve` does not start. An explicit `--project-dir` or `CHISEL_PROJECT_DIR` is used as given, repository or not. Started in `coding_projects/`, `analyze` now refuses in under 0.3 s instead of hanging for 30 minutes.
- **No MCP call blocks for minutes.** Over MCP, `analyze` and `update` run as a job. A job done within `CHISEL_MCP_WAIT_SECS` (default 25, 0 to 600) answers as before. One still running answers `status: "auto_queued"` with its `job_id`, `kind`, `progress_pct` and a hint. `job_status` waits as long for the job and returns its reply in `result` when `completed` (`error` when `failed`). A second `analyze` while one runs waits on that job instead of starting another. Sharded snapshots and `worktree_root` overlays still run inline. The CLI and HTTP server are unchanged.
- **`diff_impact` suggests the project's own Python runner.** `run` uses `python3 -m unittest tests.test_a.TestX.test_y` (dotted module names; module names past 30 tests) unless the project uses pytest: a `pytest.ini`, a `conftest.py` at the root or beside the tests, `[tool.pytest...]` in `pyproject.toml`, `[tool:pytest]` in `setup.cfg`, `[pytest]` in `tox.ini`, a test file that imports pytest, a module-level `def test_x()` (only pytest runs those), or pytest importable by `.venv`/`venv` or `python3` (checked once per project per process; `CHISEL_PYTEST_PROBE=0` skips the check).
- A job that failed was reported `completed`. It is now `failed`, with `error`. `analyze`'s `directory` is carried into its job.
- **A cargo test added since the last `analyze` is recorded under the id `analyze` will give it.** It was recorded under its module path (`tests:recursive:walks` for a test in `src/tests/recursive.rs`), so a pointer at `src/tests/recursive.rs:walks` found no result until `chisel update` and another test run. Now the module path is followed from the crate root (`a.rs` or `a/mod.rs`, an inline `mod` stays in its file) to the file that defines the function. When the output names no crate root (the hook reads stdout and stderr apart, and `chisel run` too), each crate's `src/lib.rs`, `src/main.rs` and `tests/*.rs` are tried, and a name defined in more than one file is left as before.

### Added

- **A pass records the tree it ran against.** `test_passes` entries gain `tree`, the git tree id of the working tree the tests ran against (uncommitted and untracked, not ignored, files included), and `dirty` (that tree is not HEAD's tree). `commit` is unchanged: HEAD when the tests ran. Tests run on uncommitted work and then committed as they were: HEAD's tree equals `tree`, so a reader such as Adsertio can tell the pass still describes the committed code without a rerun. Written by `record_result`, `chisel run` and `chisel capture`. The tree is written through a private copy of the index (`git add -A` into it, then `git write-tree`): the user's index is never written or locked, and `.chisel/` (and a storage folder inside the project) keeps the index's version, so recording results does not change the tree. They are excluded as `**/.chisel/**`, because git refuses an `add` whose pathspec names an ignored path literally and `.chisel/` is usually in `.gitignore`. Cost: about 57 ms per recording call (not per test) on a 5,000-file repository (69 ms against 12 ms for a call without a pass); hashing from an empty index instead took 500 ms. Outside git, on an unborn branch, or when git fails, no `tree` is written and the run is recorded as before.
- **`project_dir` on every MCP call**: the repository to answer for (absolute path; a folder inside a repository answers for its git root). One server serves several repositories; each gets its own snapshot under its `.chisel/`, opened on first use. Listed on `analyze`, `update`, `diff_impact`, `suggest_tests` and `start_job`.
- **`diff_impact` indexes a small diff before answering.** When changed files are missing from the snapshot and `auto_update` is not passed, it runs one `update` and answers again when the diff has at most `auto_update_limit` (50) code files; `auto_updated` lists the files that were missing. `auto_update: false` (CLI `--no-auto-update`) keeps the `stale_db` answer.

### Changed

- The release workflow uploads `SHA256SUMS` for the four binaries. Check it before use.
- `tools/list` is about 0.7 KB larger (`project_dir`, and descriptions of the call budget).

## [0.24.0]: 2026-11-15

From a week of Chisel 0.23.0 on a large Rust workspace (about 600 files), measured on six real diffs: useful for a one-function change, useless on a lane-sized diff (266 to 565 tests, all scored 1.0), and it never named a source-scanning guard test.

### Fixed

- **Wide diffs no longer saturate at 1.0.** A test's score was its single best edge, and every inline `mod tests` edge is 1.0. Now a test scores by the changed units it reaches, each weighted by how rare it is among the tests (`ln(1 + tests / tests reaching it)`), scaled so the best row keeps the best edge weight. A one-function diff keeps its scores and order. Rows carry `units` when a test reaches two or more. On a clone of that workspace, `ref=HEAD~6` (39 Rust files): 236 of 778 rows at 1.0 before, 3 of 889 ranked rows after, with 33 distinct scores instead of 12.
- **Past `limit`, the rest is summarised, not paged.** The reply stops before a tie that crosses the limit (`tied`) and lists `groups`: per Cargo package (or test folder) `{group, tests, top, run}`, best first, at most 20 (`groups_total` when more). The default `limit` is 50 rows (was 100): that workspace's `HEAD~6` default reply is 27,536 bytes, against 33,082 in 0.23.0.
- **A hunk inside a test names that test first, and only that test** (`source: changed_test`). Before, a test's hunk named no function, and the whole file came back, shared helpers and all. A hunk in a helper names the tests that call it; in a test file, the tests of that file whose lines call it. A struct field change names the struct's own methods' tests (sibling tier). git's hunk header is used only for a hunk in no unit. Demo: one changed assertion in `src/beta.rs` returned all five tests at 1.0; now it returns that one test.
- **`<crate>/tests/` in a workspace counts as tests** (`crates/a/tests/it.rs`), not only the root's `tests/`. `src/tests/` stays code. A test file's own history no longer adds co-change rows.
- **Names a test binds itself are not project functions.** `let page = || ..; page()`, `let err = |..|`, a parameter `write: F`: none of them call a same-named function of the crate.
- **`std::fs::write(..)` is std's**, with or without `use std::fs`. A call qualified by a std module reaches no project function unless the project has a module of that name. The one-definition shortcut no longer links it at 1.0.
- **A bare call nothing imports is a name-only guess** (weight ×0.5) among the caller's own crate, kept to functions the caller can see (`pub`, or in its module). `use super::*` in a child module file (`src/a/tests.rs`) resolves to the parent module at 1.
- **`auto_update` over the limit starts the update.** Over 50 changed files (`auto_update_limit`, `CHISEL_AUTO_UPDATE_LIMIT`) it answered `too_many_changed_files` with prose and offered the synchronous `update`. Now it starts an `update` job and returns `auto_update_job_id`; `next_steps` is `job_status` with that id, then the same call again. The CLI refreshes inline whatever the count.

### Added

- **Always-run rules** in the project's `AGENTS.md` `agent-tools` block: `chisel: always-run <paths> -> <tests>`. When a changed file (code or not) matches, `guards` lists those tests per test file with `source: always_run` and the rule. Other tools ignore the line; a line without `->` is a warning.
- **Source-reading guards are found at analyze.** A test that builds a path from `env!("CARGO_MANIFEST_DIR")` (`.join("src")`, a variable or helper joined later, `concat!`) or reads one with `include_str!`, and reads files, records the paths as `reads`. A detected scope is dropped when it is the project root or a folder holding two or more Cargo packages (`crates/**`); a crate's own folders (`crates/a/src/**`) are kept. A test that reads wider needs a rule. A change under a kept scope lists the test in `guards` with `source: reads_source`. On that workspace this finds `disk_guard`, `engine_thread_guard`, `inputguard_guard`, `wholesale_guard`, `write_policy_guard`, `authority_guard`, `reply_wait_guard` and `script_settings_guard`; `private_paths`, `print_guard` and `clock_guard` read the whole repository or every crate and need a rule.
- **`guards`**: guard tests are folded per test file, `{file, tests, source, rule | reads, changed}` (`changed` when the diff has more than one file), rules first, at most 10 (`guards_total` counts the rest). `items` stays the ranked list. The one-function diff on that workspace (`toolkits::tags`) answers 1,723 bytes: one direct row, 7 guard files, 2 commands.
- **`run`**: narrow ready-to-run commands. Per Cargo package, the targets the rows live in and their names: `cargo test -p app --lib -- tags_follow_the_authority_table`. Guard files whose tests are all named: `cargo test -p app --test disk_guard --test wholesale_guard`. pytest node ids. Past 30 names a command keeps its targets and drops the names, and `run_note` says so. `next_steps` points at them.
- **`record_result` `message` and `platform`** (CLI `--message`, `--platform`). A failure keeps its first 300 characters; the platform defaults to this OS. A pass records the commit in `test_passes`, as captured runs did. A failure after passes answers `first_failure_after: N` (batch replies: `first_failures`; captured issues: `first_failure_after` in `issue`).
- **`stats` `not_passed_since: "<ref>"` and `not_run_on: "<os>"`** (CLI `--not-passed-since`, `--not-run-on`): tests with no recorded pass on a commit containing that ref (those that passed before it first), and tests with no result on that OS. Counts are whole; ids are capped by `limit` (default 50).

### Changed

- `diff_impact` replies `{"items": [...], "run": [...]}` whenever a listed row has a runner command; it was a bare list unless `since`, `base` or a cap applied. Clients that read `items` already handle it.
- `diff_impact` lists 50 rows by default (was 100); `groups` summarise the rest. Guard tests and always-run rules are in `guards`, not in `items`.
- The snapshot is rebuilt on the first `analyze` after upgrading (the analyzer version is part of the check). On a clone of that workspace: 30,911 edges instead of 36,725.
- `tools/list` is about 0.6 KB larger (the new arguments).

## [0.23.0]: 2026-11-11

From M5 lanes on a large Rust workspace, where Chisel was the weakest tool: `diff_impact` was mostly name-matched noise, refused with "run chisel update" in worktrees, and scored only uncommitted work.

### Fixed

- **Rust calls resolve by type and path, not by name.** `Default::default()` linked every test to every `impl Default` (22,957 of that workspace's 66,265 edges); `new`, `name`, `grow` and `clear` matched across unrelated types. Now:
  - `Type::f` and `Self::f` reach only methods that type owns, read from its `impl` and `trait` blocks.
  - `x.f()` resolves through `self`, `self.field` (the field's declared type), and locals or parameters whose type is written down.
  - A std trait or type (`Default::default()`, `Vec::new()`) and a std method on an unknown receiver (`x.clear()`) link to nothing.
  - A rare method on an unknown receiver links at weight ×0.75 when the test names the owner type, else ×0.5 when at most 3 files define it.
  - A name that appears only in a string or comment is no call.

  Edges carry the resolved `owner`, so same-named methods of one file (`GlyphKey::new`, `GlyphAtlas::new`) are told apart. Reasons name the type: `direct edge to GlyphAtlas::new`, `calls Ui::new, which reaches the changed GlyphAtlas::new`.

  The caller walk resolves the same way. On that workspace, edges fell from 66,265 to 31,859, and the store from 11.8 to 11.3 MB. `analyze` CPU time is unchanged within noise (median 10.4 s vs 10.7 s over 7 runs).
- **`diff_impact` on a branch or a detached worktree diffs from the merge-base with main**, not from main's tip. Main's newer commits counted as changes, and files the branch lacks were "missing from the analysis database" forever, even after `update` and `analyze`. A file deleted since the base is no longer reported missing, and diffs use `--relative`.
- **`analyze` after upgrading Chisel rebuilds the snapshot.** The unchanged-tree shortcut returned the old version's summary and kept its edges; `analyzer_version` is now part of the check.
- **CLI `analyze --force` on more than 300 files runs inline.** It used to queue a job, then the process exited and took the job with it, so the job stayed `queued`. CLI `start-job` now waits for its job and prints the final status.
- **`chisel <command> --help` works for every command** (`diff-impact --help` said "Unknown command"), and so does `chisel help <command>`.
- `stale generation` (another process wrote the snapshot during the call) now says to run the command again.

### Added

- **`diff_impact` `since`** (CLI `--since REF`): every change from the merge-base of REF and HEAD to the working tree, committed or not. The reply is `{"items": [...], "since", "base"}`. `since` and `ref` together give `status: "error"`; an unknown ref gives `git_error` with a hint.
- **Worktree overlays: `worktree_root`** (CLI `--worktree PATH`) on the 15 tools that read the snapshot. Each answers for that git worktree from main's snapshot:
  - Main's snapshot is never written. A copy under `.chisel/overlays/<hash>/` re-indexes only files whose content differs (new, changed, deleted), with an mtime and size check on each call.
  - The overlay is rebuilt when main's snapshot changes, and pruned once its worktree is gone.
  - Replies add `worktree` and `overlay_files`.
  - A missing path, or a checkout of another repository (git common dir differs), is a one-line error.
  - The CLI and `serve-mcp` started inside a linked worktree, with no directory flags and no store of the worktree's own, use it automatically.
  - Without `worktree_root`, replies are as before. With shards configured, `worktree_root` answers `unsupported`.

  On a fresh worktree of that workspace with a one-line edit, the first MCP call takes 1.2-1.7 s and later ones 0.26-0.78 s. The same query on main without an overlay takes 0.04-0.55 s.
  - Files git reports as unchanged since main's analyzed commit, in both checkouts, are stamped by stat and never read. A fresh checkout's first read of every file cost 6 s here.
  - Files the worktree holds with main's content are read from main's checkout.
  - A line-ending-only difference from main's file is no change.
  - The worktree's git commands use a private, refreshed copy of its index (`GIT_INDEX_FILE`), so they do not re-read racily clean files. Chisel never writes the worktree's own index.
  - Overlay saves skip fsync: the overlay is a cache that can be rebuilt.
- `update` runs the git history of changed files in parallel with the edge rebuild.
- Row `source: "sibling"`, ranked last together with `co_change`. When no test calls a changed function, Chisel lists the tests of other methods of the same type (Rust), at half weight. Before, it listed the tests of every function in the file at full weight.

### Changed

- `diff_impact` and `impact` rank in tiers: direct and import rows, then `call_graph`, then `sibling` and `co_change`.
- `co_change` rows are added only for a changed file that no test calls into.
- Usage errors (unknown command, unknown flag, a flag without its value) exit 2 instead of 1.
- Tool descriptions say when to call each tool (after an edit, to pick which tests to run), and the `initialize` instructions mention `since` and `worktree_root`.
- CI and release run macOS jobs on `macos-latest`: GitHub no longer runs the `macos-14` image.
- `tools/list` is 14.8 KB with every group on, up from 13.0 KB, because of `worktree_root` and `since`. The golden default output is this release's.

## [0.22.0]: 2026-11-05

From a re-check on a large Rust workspace: suspects from crates the failing test cannot reach, and `diff_impact` missing tests that reach a changed function through a caller.

### Fixed

- **A Rust test links only to code it can reach.** In a Cargo workspace a test's edges, heuristic edges and cross-shard edges now go only to its own crate, its `[dependencies]` (transitively) and its `[dev-dependencies]`, read from the `Cargo.toml` files (`path` and `workspace = true` deps; `[build-dependencies]` excluded). Issue suspects apply the same rule, so snapshots written by older versions benefit too. On that workspace: 15,491 of 73,273 edges (21%) pointed into crates the test cannot reach; now none, and 54,991 edges in all.
- **Suspects from unreachable crates (I1/I2).** `crates/lux/src/bvh.rs:new` came from `Vec3::new`: the extractor skipped `pub struct Vec3` (it read `struct` only at the start of a line), so the type fallback treated `impl MulEach for Vec3` in `bvh.rs` as a declaration and kept that file's `new`. `crates/app/src/streaming.rs:front` came from the assertion message `"front (+Z) away from the wall"`, read as a call, and its `new` from `Cell::new` with `use std::cell::Cell`, matched to a `struct Cell` in `streaming.rs`. It scored 1.0 because unchanged suspects score by summed edge weight (two edges, 1.2), file churn (2.9, capped at 2) and recency (edited that day). Now: the crate filter; `call_sites` skips strings, raw strings, char literals and comments; a `Type::` or `module::` qualifier imported from `std`, `core` or `alloc` matches no workspace file; and Rust `pub`/`pub(crate)` structs, enums and traits are extracted, with the kind taken from the keyword (`public enum` in Java is now `enum`, not `class`) and a body-less `struct X;` ending on its own line.

### Added

- **`diff_impact` and `impact` follow callers (`depth`, default 2).** Test edges link a test to what it calls itself, and when a changed function had a direct test, its callers' tests were dropped. Depth 2 adds tests of the changed functions' callers, depth 3 their callers' callers; `depth: 1` restores direct hits only. Callers are read from the source at query time through the same call-site narrowing as edges, limited by Rust visibility (private: its module; `pub(crate)`: its crate; trait methods: anywhere) and the crate graph. A function with more than 40 callers is not walked past. Rows have `source: "call_graph"`, a reason such as `calls aligned, which reaches the changed yaw_toward (1 call away)`, half the edge weight per hop, and come after direct hits. CLI: `--depth N`.
  Measured on a copy of that workspace with 40 panic mutants in four crates (a mutant panics on entry, so the tests that fail are the ones that run it), counting reported tests in the mutated crate: depth 1 found 312 of 475 failing tests at 42% precision, depth 2 353 (+41 true, +14 false), depth 3 363 (+51, +19). 0.21.0 found 354 at 38% precision. A warm MCP `diff_impact` call takes 85-96 ms at depth 1 and 107-128 ms at depth 2.
- `diff_impact` names changed functions by the snapshot unit each hunk falls in, as issue suspects do, instead of git's hunk header. Inside an impl block the header is `impl X {`, which matched nothing and silently widened the answer to every test of the file.

## [0.21.0]: 2026-11-05

Fixes from a live test on a large Rust workspace (587 code files, 2,384 tests, about 317k lines).

### Fixed

- **The snapshot no longer outgrows what Chisel can read (B1).** On that workspace `analyze` wrote 98.9 MB with 461,698 test edges, the JSON reader refused anything over 32 MiB, and every later process failed, including `serve-mcp` at startup. Three changes:
  - Rust tests take their calls from their own body plus the same-file helpers they call, not from every test in the file.
  - A called name defined in several files (`new`, `parse`, `len`) is narrowed by how it is called: `Type::f` keeps files declaring `Type`, `module::f` files named after the module, a free call its own file, crate or `use` path; an ambiguous `.method()` with more than three definitions is dropped. Applies to Rust, C and C++.
  - `test_edges` and `blame` are stored as compact tables (column names, one string list, rows of indexes) and expanded on load, so readers are unchanged.
  On that workspace: 461,698 -> 73,273 edges, 98.9 MB -> 10.3 MB, `analyze` about the same (7.0-7.3 s), and a new MCP server starts in 156 ms instead of failing. The reader and the writer now share one 1 GiB limit, and the writer refuses past it with an actionable message.
- **A broken snapshot is no longer silent (B2).** `capture`, `capture --hook` and `issues --brief` print one line, `chisel: snapshot unreadable (<reason>); run chisel analyze to rebuild it`, and still exit 0.
- **Suspects name the function that changed (B3).** Hunks are mapped to the innermost code unit whose lines cover them, not to git's hunk header (the line before the hunk, `impl ...` inside an impl block). When the changed function is not one the test calls, the reason says so instead of labelling a called, unchanged function with the change.
- **Reverting an uncommitted break is recorded as a revert (B4).** A new issue records the uncommitted diff at failure; when the test passes with no change against the failing commit, the issue closes as `reverted uncommitted change` with those files, not `none (...flaky?)`.

### Changed

- A save no longer re-parses the snapshot to check its generation when the file is the one this process loaded (same mtime and size).

## [0.20.0]: 2026-11-05

Automatic issue logging and traceability. Test runs the agent already makes become issues linked to the code and history behind them, with no model tokens spent on capture.

### Added

- `chisel capture` parses test output from cargo test, pytest (verbose, default and `-q`), Jest (text and `--json`), Vitest, go test (text, `-v`, `-json`) and node:test (TAP and spec) into failing tests with a one-line error and `file:line`. It records every result in `test_results`. `--hook` reads a Claude Code PostToolUse payload. It prints nothing unless an issue is new, reopened or fixed (then one line, returned to the agent as `additionalContext`), always exits 0, skips non-test commands before any work, and does nothing without a snapshot.
- Issues are deduplicated by test id plus the error with numbers, paths, hex addresses and times removed, with first and last seen (time and commit), a count and a capped excerpt. New issues get up to three suspects: code the test covers (test edges) that changed since the test last passed, from one `git diff`, ranked by change size, uncommitted edits, recency and churn, each with a one-line reason.
- When the test passes again the issue closes with the fixing commit (or `uncommitted`) and the files changed since the failure; the same failure later reopens it. A pass counts only on evidence: the test is listed as passing, its file or package passed, the command named its file, or its runner ran the whole suite.
- MCP group `issues` with `issues` (compact rows, about 150 bytes), `issue` and `trace`. CLI: `chisel issues [--all] [--since] [--brief]`, `chisel issue <id>`, `chisel trace <file> [--unit fn]`.
- `chisel hook-install [--write]` prints the PostToolUse and SessionStart hooks, or merges them into `.claude/settings.local.json` idempotently. `chisel issues --brief` prints at most two lines for SessionStart, nothing when no issue is open.
- `chisel run` logs issues the same way and now records cargo, go, node and Vitest results too.

### Changed

- `tools/list` with every group on is 12.8 KB (three new tools); the golden default-output test now uses this release's output.

## [0.19.0]: 2026-11-05

Tool groups, chosen by agents. An `agent-tools` block in a project's `AGENTS.md` (or `CHISEL_TOOLS` / `CHISEL_DISABLE`) switches off the parts of Chisel an agent does not use, so their schemas stop costing context. The rules follow the suite-wide convention. With no block and no env var the MCP output is byte-identical to 0.18.0, except that `initialize` now always advertises `capabilities.tools.listChanged: true`.

### Added

- An `agent-tools` fenced block in the project root's `AGENTS.md` takes `chisel: tools <list>` and `chisel: disable <list>` lines; lines for other tools are ignored, and a block nested inside another fenced block (a documentation example) is not read. A bad name or an attempt to switch off `core` is ignored and reported as a warning line in the `initialize` instructions and `stats`, never fatal. The file is re-read when its mtime or size changes, and `notifications/tools/list_changed` is sent before the response when the visible tools change; `capabilities.tools.listChanged` is always true, so a block added mid-session also takes effect.
- `CHISEL_TOOLS` (allowlist) and `CHISEL_DISABLE` (denylist) override the file's `tools` and `disable` lines key by key and shape the stdio MCP surface by group or tool name. Groups: `core` (always on: `analyze`, `update`, `diff_impact`, `impact`, `suggest_tests`, `record_result`, `stats`), `risk`, `history`, `maintenance`, `locks`. `locks` and `history` are names shared across the suite. Case and whitespace are ignored; an empty or whitespace-only value counts as unset; `all` is accepted in `CHISEL_TOOLS`.
- A hidden tool is absent from `tools/list`. Calling it returns `isError` with one line naming the group and the variable to change.
- An unknown name, or `core` or a core tool in `CHISEL_DISABLE`, stops `chisel serve-mcp` at startup with one line on stderr and exit code 2, so the client shows the server as failed.
- When a switch is set, the `initialize` instructions end with one line naming the groups on and off, and `stats` reports the same line. A test checks the default `initialize` and `tools/list` against the 0.18.0 release byte for byte, apart from `listChanged`.

`tools/list` is 11,596 bytes with every group on, 9,312 with `locks` off, 9,721 with `history` off, 7,437 with both off, and 3,347 with only `core`. The CLI and the HTTP API are unchanged.

## [0.18.0]: 2026-11-05

Agent-facing speed and output size. `analyze` reads git history in one batched stream instead of one git process per function and per file, `tools/list` and risk rows are about half the size, and lock and tool errors say what to do next. The crate still links only the standard library.

### Fixed

- A Rust `#[test]` inside a `#[cfg(test)]` module now links to the code in its own file, and takes its calls from its own lines rather than the whole file. `impact` and `suggest_tests` on such a file no longer come back empty or fall back to every test in the repo.
- `diff_impact` no longer returns `[]` when the changed function has no direct test. It falls back to the tests of that file and says so in `reason`. An edit that starts on a signature line is credited to that function, not to the one before it.
- `cargo test --release` passes. The durability tests ran helper subcommands that only existed in debug builds; the helpers now live in the test binary.

- Function churn counts real diff lines. Parsing `git log -L` output used to count indented context lines that begin with `+` or `-` (a docstring bullet, a continued expression), skip changed lines whose text starts with `++` or `--`, and split commits on any line containing `COMMIT_START`.
- `risk_map` and `test_gaps` no longer rank code under test-support directories (`tests/`, `fixtures/`, `testdata/`, ...) when `exclude_tests` is on. On Trammel the top three "risky files" were sample projects under `tests/archetypes/`.

### Changed

- `analyze` reads function churn and blame from one batched `git log -p` stream and replays git's `-L` and blame rules in-process (`src/history.rs`), instead of one `git log -L` per function and one `git blame` per file. On a 144-file Trammel clone `analyze` went from 10-19 s to 0.5-1.1 s; on a large Rust workspace (587 code files, 791 commits) from 160-243 s to 9-17 s. Above 2000 code files, where there is no function churn, blame stays one `git blame` per file as before. Results matched real git for 1952 functions and 306 files across four repositories; files the stream cannot replay exactly still spawn git. `update` uses the same path for the files in scope and lists files and new commits together.
- `diff_impact` reads every changed function from one `git diff -U0` and, when the ref is HEAD (or the one passed), runs it in the same round as the branch lookup, the untracked listing and the file list.
- `risk_map` and `triage` rows drop fields that are zero, null, false or empty (about half of each row). `file_path`, `risk_score` and `flakiness_trend` always stay.
- `tools/list` is 11.6 KB instead of 19.2 KB. Descriptions say what each tool answers and when to call it; arguments are unchanged.
- A refused `acquire_file_lock` returns the holder's `purpose`, `ttl_remaining` and a `reason`. A failed `release_file_lock` or `refresh_file_lock` says who holds the lock or that none exists. An unknown tool name lists the valid tools. An unknown CLI flag points at `chisel <command> --help`.
- The benchmark harness reports argument errors in its own words (`missing --python, --small, --large`) instead of argparse's.
- `scripts/benchmark_parity.py` is now `examples/benchmark_parity.rs` (std-only, same report and exit codes). On Windows it keeps snapshots in the absolute temp directory; `/tmp` there is drive-relative.

## [0.17.0]: 2026-11-03

The Rust binary picks up the Python 0.15.1 behaviour that 0.16.1 still missed: stdio MCP framing, the flags and directory scopes that did not reach the engine, test detection for Java, Kotlin, C#, Swift, and C++, `chisel migrate`, and `CHISEL_DEP_EXTRACTOR`. The crate still links only the standard library. Figures below are copied from `scripts/benchmark_results.md`. None are estimated.

### Added

- **Stdio MCP.** `chisel serve-mcp` answers newline-delimited JSON-RPC, the framing standard MCP clients send. A client that sends `Content-Length` headers still gets a `Content-Length` reply. `initialize` reports the crate version in `serverInfo.version`.
- **`chisel migrate`.** Copies recorded test results, including duration and timestamp, from a legacy SQLite `chisel.db` into `.chisel/store`. A sibling `-wal` file is read when one is present. Other commands leave `chisel.db` alone.
- **`CHISEL_DEP_EXTRACTOR`.** Names an executable that reads one source file and returns import and call dependencies. `dep_extractor` in `.chisel/extensions.toml` is the same hook, and that file is ignored unless the process was started with `--allow-repo-extractor`. If `CHISEL_BOOTSTRAP` points at an executable, that program is used. A Python import path is not loaded.

### Changed

- **Flags and scopes.** Commands now take the flags and directory scopes the engine already understood. `impact --functions` limits the direct edges to those names. `suggest-tests` accepts a directory, and it ranks Java, C#, and Swift methods. A file that is not in the snapshot returns `stale_db` unless `working_tree` is set. `churn --unit` returns one function row. `coupling` accepts `--min-count` and `--working-tree`. `risk-map` accepts a directory and `--proximity` (proximity stays on unless `--no-proximity` is passed). `triage` accepts `--top-n`. `risk-map`, `test-gaps`, and `triage` accept `--no-exclude-tests`.
- **Test detection.** Java and Kotlin methods marked `@Test`, `@ParameterizedTest`, or `@RepeatedTest` are test units even when the method name does not start with `test`. C# sees `[Fact]`, `[Theory]`, `[Test]`, and `[TestMethod]`, including attributes stacked above the method. Swift sees `@Test`. C and C++ macros `TEST`, `TEST_F`, `TEST_P`, `TEST_CASE`, `SCENARIO`, `BOOST_AUTO_TEST_CASE`, and `BOOST_FIXTURE_TEST_CASE` become test units.
- **Large-tree speed.** Test edges resolve through a path-suffix index instead of scanning every code unit for every import. Test-gap checks use a set of covered ids. An unchanged snapshot file is not read again. Warm analyse and warm update skip files that have not changed. Python methods that follow a triple-quoted string are detected. On the large tree both snapshots have 829 test units, and the `(file, name)` pairs match. The earlier Rust count of 822 missed eight methods in `tests/migrations/test_multidb.py` and added one placeholder for `tests/bash_completion/management/commands/test_command.py`, which defines no test functions.

### Benchmarks

Median milliseconds from five runs, minimum and maximum in parentheses. Machine: Linux 6.12.94+, 4 vCPUs, Intel Xeon, 15.6 GiB RAM, rustc 1.97.0, Python 3.12.3. The large repo is the django package from django/django (about 1000 code files) plus 80 of its test modules. History is 38 commits of at most 100 paths each. Rust's median is lower on every command in this table.

| Command | Python large | Rust large |
|---|---:|---:|
| startup | 71.6 (64.7–76.1) | 0.4 (0.2–0.5) |
| cold_analyze | 13692.5 (13542.5–14014.5) | 8034.2 (7627.3–8398.0) |
| warm_analyze | 8646.5 (8604.2–8754.3) | 63.0 (61.3–77.9) |
| warm_update | 146.4 (139.1–163.6) | 68.8 (65.3–71.2) |
| impact | 111.9 (106.5–113.3) | 45.4 (44.6–48.2) |
| suggest_tests | 125.9 (121.5–131.0) | 46.0 (44.6–51.9) |
| risk_map | 253.6 (233.9–261.0) | 57.5 (55.8–64.0) |
| test_gaps | 163.4 (161.9–180.5) | 73.1 (65.0–76.5) |
| triage | 254.4 (239.9–262.7) | 94.9 (93.3–97.5) |
| churn | 65.2 (64.4–69.0) | 48.8 (46.0–51.4) |
| coupling | 64.1 (63.3–66.1) | 47.7 (41.8–53.4) |
| stats | 67.4 (66.5–68.6) | 46.0 (45.0–51.0) |

Peak RSS for those same runs, in KiB. This is the highest VmHWM sampled from `/proc` during each run.

| Command | Python large | Rust large |
|---|---:|---:|
| startup | 23040 | 2860 |
| cold_analyze | 60808 | 96600 |
| warm_analyze | 54716 | 40604 |
| warm_update | 27200 | 40628 |
| impact | 28264 | 40656 |
| suggest_tests | 34932 | 40636 |
| risk_map | 52540 | 40592 |
| test_gaps | 59680 | 46208 |
| triage | 52552 | 49488 |
| churn | 23752 | 40648 |
| coupling | 23656 | 40664 |
| stats | 25844 | 40644 |

After the timed runs the large Rust snapshot was 10463225 bytes and mentioned 829 test units. The large Python snapshot had 829 test units and 10267 test edges. The small sample, a two-file Python repo, had 1 test unit on both sides. Reproduce with `scripts/benchmark_parity.py`.

## [0.15.1]: 2026-07-09

### Fixed

- **Doc honesty for `risk_map` defaults**: `ImpactAnalyzer.get_risk_map` Args docstring and `CLAUDE.md` coverage-mode bullet still said `coverage_mode="unit"` was the default after 0.15.0 switched runtime/CLI/schema to `"line"`. Docs and a regression test now match the shipped signature.

## [0.15.0]: 2026-07-09

### Changed

- **CLI ↔ engine/MCP parity for analysis flags**: `risk-map`, `triage`, `diff-impact`, `suggest-tests`, and `test-gaps` now expose `--working-tree` / `--auto-update` / `--exclude-new-file-boost` where the engine already supported them. `risk-map` defaults match the engine: `--coverage-mode line` and proximity **on** (`--no-proximity` to disable). Previously the CLI defaulted to unit coverage with proximity off, so `chisel risk-map` and MCP `risk_map` could disagree.
- **Risk score single source of truth**: composite weights live in `risk_meta._BASE_RISK_WEIGHTS` and are applied via `compose_risk_score()` / `hidden_risk_from_dynamic_edges()` from both `compute_risk_score` and `get_risk_map` (no more divergent hardcoded 0.35/0.25/… literals).
- **Honest `stale_tests` surface**: no longer advertises a no-op `working_tree` parameter; description and dispatch state that only analyzed DB edges are used.
- **Docs**: `PLAN_NEXT.md` marks shipped static-import persistence and branch co-changes as done; documents remaining cross-shard edge limitation; `ARCHITECTURE.md` / agent playbook / README aligned with v0.15 defaults and CLI flags.

### Added

- Regression tests for CLI/engine default parity, schema honesty (`coverage_mode` line default; no `stale_tests` working_tree), flag forwarding, and `compose_risk_score` weight math.

## [0.14.0]: 2026-06-11

### Added

- **Claude Code skill** (`skills/SKILL.md`): an installable agent skill distilling the day-to-day Chisel protocol (analyze → diff_impact → `chisel run` → triage), v0.13 behavior notes, `source` trust ordering, and empty-result remedies. Copy to `~/.claude/skills/chisel/SKILL.md`; mirrors the Wikifier skill pattern.

### Changed

- **Agent-facing docs refreshed for v0.13**: `docs/AGENT_PLAYBOOK.md` gains v0.13 behavior notes (gitignore-aware scanning + `CHISEL_INCLUDE_IGNORED`, real CLI exit codes, `edge_rebuild_skipped`) and links the skill; README features list now documents gitignore-aware scanning.

## [0.13.0]: 2026-06-11

### Fixed

- **gitignore-aware scanning** (resolves `Logged_issues/2026-06-11_directory-scoped-analyze-walks-all-tests.md`): the engine code scan and test discovery walked everything under the project root, including gitignored trees (vendored deps, build output, bulk fixture dirs) — on a repo with a 10k-file ignored fixture tree, test discovery found 3,895 test files and updates ran 18+ minutes. Both walks now filter through `git ls-files --cached --others --exclude-standard` (tracked + untracked-but-not-ignored, so working-tree analysis still sees new files) and never traverse ignored trees. Set `CHISEL_INCLUDE_IGNORED=1` to disable; non-git projects are unfiltered as before.
- **CLI exit codes**: the console script ran `sys.exit(main())`, and `main()` returns the result dict — so every successful `chisel` command exited 1 and dumped the raw dict to stderr, breaking `chisel analyze && ...` scripting. The new `cli_entry` entry point converts results to real exit codes (`status: error|git_error` → 1, everything else → 0; `chisel run` passes through the test runner's code).

### Changed

- **`build_test_edges` is ~76× faster with byte-identical output** (A/B-verified against the previous algorithm on the same input: 14,667 edges, 17.6s → 0.23s). Match results are memoized per module path and dependency extraction per test file; previously every dep of every test *unit* scanned every code unit (33M `_matches_import_path` calls on this repo alone — the dominant cost of `analyze`/`update`, and the real culprit behind multi-minute updates on monorepos).
- **`update()` skips edge rebuilding when nothing changed**: with no changed files and no new commits, the discover/rebuild phases are skipped and the result includes `edge_rebuild_skipped: true`. Per-function `git log -L` churn is now restricted to changed files (plus files touched by new commits) instead of every function in the project. Net on this repo: no-op update ~18s → 0.14s; single-file update ~19s → 1.4s; full analyze 19.4s → 2.3s.

## [0.12.0]: 2026-06-11

### Added

- **`cancel_job` MCP schema**: the tool existed in the dispatch table but had no `_TOOL_SCHEMAS` entry, so it was invisible in `GET /tools` and stdio tool listings (callable only if an agent already knew it existed). All 26 tools are now advertised; a regression test enforces schema/dispatch parity.
- **`shard` parameter exposed end-to-end**: `analyze`, `update`, and `start_job` now accept `shard` through the MCP schemas + dispatch table, and the CLI gains `--shard` on `analyze`, `update`, and `start-job`. Previously the engine supported it but neither interface forwarded it, despite `docs/AGENT_PLAYBOOK.md` documenting the usage. `start_job` also validates unknown shard keys up front and returns a clean error.

### Fixed

- **`chisel run` was completely broken** (two independent bugs, found by dogfooding): (1) its positional argument was named `command`, which collided with the subparser dest — `main()` then crashed with `TypeError: unhashable type: 'list'` on every invocation; (2) `_PYTEST_RESULT_RE` anchored the status at end-of-line, but real `pytest -v` output appends a progress suffix (`PASSED [ 16%]`), so even a direct call never parsed real output. Both fixed; `chisel run -- pytest tests/` now records results end-to-end, with regression tests through `main()` and against real-format output.
- **Cross-thread shard leak**: `_with_shard()` mutated shared engine attributes (`storage`/`lock`/`impact`/process lock), so a background job analyzing one shard could silently redirect concurrent tool calls on other threads (HTTP MCP server, parallel agents) to the wrong shard DB. The override is now thread-local via properties; a regression test exercises two threads concurrently.
- **Unknown-shard errors crashed**: the error path used `sorted(self._shard_engines)` over keys containing `None`, raising `TypeError` instead of returning the error dict.
- **Swift Testing `@Test` detection was dead code**: a framework-name mismatch (`swift_test` vs the actual `xctest`) made the Swift regex unreachable — Swift `@Test` functions were only matched by accident via the Java regex. Now routed correctly, with support for `@Test("description", ...)` arguments, stacked attributes (`@MainActor`, `@available(...)`), and same-line `@Test func f()` declarations.
- **Java/Kotlin parameterized annotations hid test methods**: `@ValueSource(ints = {1, 2, 3})`, `@CsvSource(...)`, and `@Test(expected = ...)` broke the annotation regex, so common JUnit 5 parameterized tests were not detected.
- **C# stacked attributes hid test methods**: `[Fact]` followed by `[Trait("a", "b")]` (standard xUnit categorization) was not matched.
- **`test_gaps` could erase all gaps in barrel/re-export-heavy projects**: when static-import resolution claimed every gap file was covered, the filter emptied the list and reported a false "all code units have test coverage". If filtering would drop everything, the original gaps are now preserved.
- **`suggest_tests` working-tree source labeling**: a constant ternary labeled every stem-matched suggestion `working_tree`; DB-known tests matched by stem now correctly report `source: "fallback"`.
- **Storage dir validation**: passing `:memory:` (or a `file:` URI) as `CHISEL_STORAGE_DIR` / `storage_dir` silently created a literal `:memory:` directory on disk. These are now rejected with a clear `ValueError` (multi-process coordination requires an on-disk lock file).
- **`_quantize_gap` clamps to 1.0** to guard against float rounding pushing coverage gap above the documented bound.
- **README**: replaced 23 typographic smart quotes — the MCP config JSON example was not copy-paste valid.

### Changed

- **`next_steps`**: the `diff_impact` hint for `record_result` now includes concrete `test_id`/`passed` arguments instead of an empty args dict (record_result has required fields).

### Removed

- Dead code: `Storage._ensure_main_conn()`, `ImpactAnalyzer._import_graph_undirected_neighbors()`, the unreachable `swift_test` branches, and a redundant duplicated conditional in `_suggest_tests_impl`.

## [0.11.0]: 2026-05-15

### Added

- **File lock integration with main analysis**: The 6 advisory file-lock tools are now wired into core outputs instead of appearing as a disconnected subsystem. `analyze`/`update` responses include `active_file_locks` (count) and `locked_files_sample`. `risk_map` (files + `_meta`) and `triage` (per-file + `summary`) now surface `locked_by` (agent id), `active_locks`, and `lock_claims` for files that have active locks from `acquire_file_lock`. Works with `working_tree` untracked files. Closes the Phase 15 gap reported by `ChiselJobLockFlakinessOrchestrator`.

- **Observable effects from `record_result`**: `suggest_tests` result items now include `failure_rate` and `failure_boost` (the exact multiplier applied to relevance). Combined with `test_instability` already present in `risk_map` breakdowns, the impact of logging flaky test outcomes is now directly visible to LLM agents (addresses the "100+ calls accepted but no visible effect" observation).

- **Uniform risk score detection**: `risk_map` `_meta` (and `triage` summary) now reports `uniform_risk_groups`, `max_identical_risk_files`, and a `warnings` entry whenever 3+ files share the exact same risk score (e.g. five Phase 15 synthetic modules all scoring 0.75 due to identical churn + coverage + complexity). This gives agents the explicit "uniform_components" / low-differentiation flag that was missing in the CrossMCP probes.

### Changed

- **`coupling` now supports `working_tree=true`**: For files not yet in the analysis DB, performs on-disk static import/require extraction (via `TestMapper`) and returns `import_partners` + non-zero `import_coupling` / `effective_coupling` immediately. CLI gains `--working-tree`. Dramatically improves coupling signal during active refactoring (Phase 16 `ImportGraphRewriter`, Phase 15 polymorphic fuzz, moved modules, etc.) without waiting for a full `analyze`/`start_job`.

- **`stale_tests` accepts `working_tree` parameter** (MCP schema + dispatch parity with `test_gaps`, `diff_impact`, `risk_map`, `suggest_tests`, `coupling`). Full detection of dangling imports in untracked test files remains a Phase 16 target.

- **Background job (`start_job` / `job_status`) robustness**: Added guard that resets the in-progress flag and marks the job failed if `threading.Thread.start()` fails after the flag has been set. Combined with existing per-phase `_set_bg_progress` / `_record_job_event` buffering, cancellation support, and 30 s SQLite `busy_timeout` + retry logic, this reduces the "job layer timeout / background thread not returning" flakiness seen on 22-file Phase 15 challenge dirs.

### Fixed

- Multiple MCP tool surfaces for parallel-agent + heavy working-tree use cases, as exercised by the 25-tool live probe matrix in the RecipeLab_alt Phase 15 validation campaign (`ExhaustiveMCPToolExerciser`, `CrossMCPConsensusSelfHealingOrchestrator`, 200+ file relocation waves, BaseImporter/BaseExporter, RouteLoader split, etc.).

**Grok Build** edited this iteration while closing the `chisel_open.md` findings (subsequently renamed `chisel_closed.md`).

## [0.10.0]: 2026-04-29

> Reconstructed from the release commit — the original entry was never added
> to this file, which is why the v0.10.0 GitHub release had no notes.

### Added

- **Dynamic `require()` detection** (`DynamicRequireChainTracer`): variable refs, template literals, string concatenation, conditional and eval-based loading. Variable taint tracking upgrades resolvable variables to `tainted_import` (confidence 1.0); confidence blends into edge weights; dynamic/eval edge density feeds `hidden_risk_factor` in risk scoring. `shadow_edge_count` / `dynamic_edge_count` exposed in `risk_map`.
- **Circular dependency reporting**: Tarjan SCC-based cycle detection surfaced via risk-map `_meta`.

### Fixed

- Symbol-collision fix in test edge matching.

## [0.9.2]: 2026-04-17

### Fixed

- **CI lint failures**: Resolved 29 ruff errors blocking the CI matrix. `chisel/engine.py` — `JobCancelledError` and `logger` moved below the import block (was triggering 12× E402); removed unused `StaticImportIndex` import (F401); removed unused `lang = self.mapper.detect_framework(tf)` local (F841). `chisel/mcp_server.py` — removed unused `from socketserver import ThreadingMixIn` (F401). `examples/extractors/lsp_symbol_extractor.py` — removed unused `import uuid` (F401). `examples/extractors/swift_syntax_extractor.py` — added `# noqa: F403 / F405` on the star import and the symbols it provides (intentional — optional third-party dep). `tests/test_language_frameworks.py` — removed unused `import os` (F401). No behavior changes.

## [0.9.1]: 2026-04-17

### Fixed

- **Silent exception swallowing**: `engine._load_shard_config` now logs a warning when `.chisel/shards.toml` fails to parse instead of silently returning an empty config. `storage._execute` / `_executemany` now emit a warning (in addition to the existing debug-level retry logs) when SQLITE_BUSY persists past the retry cap. `static_test_imports.StaticImportIndex` now debug-logs the path and error when an untracked test file cannot be read, instead of silently skipping it.
- **`_try_auto_update` race window**: `_scan_code_files()` is now called inside the exclusive lock held by `_try_auto_update`, so concurrent writers cannot add files between the scan and the hash-based change check.
- **`auto_update` skip reasons surfaced to agents**: When `auto_update=True` is requested but skipped (either because a background job is running or because more than 50 files changed), the response now includes an explicit `auto_update_skip_reason` field and a reason-specific hint. Applied to `suggest_tests` and `diff_impact` stale-DB envelopes; `test_gaps` (which returns a bare list) logs a warning instead. `risk_map` and `triage` already exposed this via `_meta`.

### Changed

- **Documentation parity sweep**: Tool count (`22`/`24` → `26` = 20 functional + 6 file-lock), CLI subcommand count (`17`/`18` → `28`), and SQLite table count (`10`/`13` → `17`) corrected across `CLAUDE.md`, `README.md`, `CONTRIBUTING.md`, `ARCHITECTURE.md`, `COMPLETE_PROJECT_DOCUMENTATION.md`, and `wiki-local/spec-project.md`. `ARCHITECTURE.md` tool table gained `optimize_storage` and `cancel_job` and fixed the file-lock tool names (`acquire_lock` → `acquire_file_lock`, etc.) to match `schemas.py`.

## [0.9.0]: 2026-04-15

### Added

- **Monorepo SQLite sharding**: Large repos can now shard analysis data across multiple SQLite databases. Set `CHISEL_SHARDS=frontend,backend` (or create `.chisel/shards.toml`) to split data by top-level directory. Query tools (`risk_map`, `triage`, `diff_impact`, `impact`, `test_gaps`, `stale_tests`, `suggest_tests`, `stats`) automatically aggregate results across shards. Write tools (`analyze`, `update`, `record_result`) route to the correct shard based on file path.
- **`analyze` auto-fallback to background job**: `tool_analyze` now scans the repo before starting a full forced analysis. If `force=True` and the repository contains more than 300 code files, it automatically queues a background job via `start_job` and returns `{"status": "auto_queued", "job_id": ..., "kind": "analyze"}` to avoid MCP timeouts on large repos.
- **`exclude_new_file_boost` parameter**: Both `risk_map` and `triage` now accept `exclude_new_file_boost=True`. When set, the 0.5 additive boost for files with zero churn and zero coverage is suppressed, making long-term risk rankings more stable.
- **`auto_update` parameter for read-only tools**: `diff_impact`, `suggest_tests`, `risk_map`, `test_gaps`, and `triage` now accept `auto_update=True`. When the DB is stale (missing changed files), Chisel attempts a lightweight inline `update()` before returning results. Capped at 50 changed files and skipped when a background job is already running.
- **`chisel run` CLI subcommand**: `chisel run -- <test-command>` runs tests and automatically calls `record_result` for each detected test. Supports pytest (via `-v` output parsing) and Jest (via `--json` output file). Go and Rust are scaffolded for future extension.
- **Extractor plugin examples**: Added `examples/extractors/tree_sitter_js_extractor.py`, `swift_syntax_extractor.py`, and `lsp_symbol_extractor.py`, plus `docs/EXTRACTOR_ECOSYSTEM.md` with install instructions and bootstrap snippets.

### Changed

- **Documentation**: `README.md`, `docs/LLM_CONTRACT.md`, `docs/AGENT_PLAYBOOK.md`, `docs/CUSTOM_EXTRACTORS.md`, and `ARCHITECTURE.md` updated for sharding, auto-fallback, and extractor ecosystem.

## [0.8.3]: 2026-04-14

### Fixed

- **Version sync**: `chisel.__version__` was out of sync with `pyproject.toml` in the 0.8.2 release, causing CI failures.

## [0.8.2]: 2026-04-14

### Added

- **`optimize_storage` MCP tool**: Runs `PRAGMA optimize` and conditionally `VACUUM` when the WAL file grows large, reducing fragmentation and stale query plans after months of incremental updates.
- **Incremental import graph rebuilds**: `_rebuild_import_edges()` now only deletes and rebuilds edges for changed files instead of clearing the entire table. This turns an `O(all_files)` operation into `O(changed_files)` and keeps 1k+ file monorepo updates under 3 seconds.
- **Directory-scoped `suggest_tests`**: `tool_suggest_tests` accepts a `directory` parameter and returns aggregated suggestions for all code files under that path.
- **Background job cancellation & events**: Added `cancel_job` tool, `cancel_requested_at` flag on `bg_jobs`, `JobCancelledError`, and a `job_events` table. `analyze()` / `update()` check for cancellation at phase boundaries and record progress events.
- **Framework fixture test suite**: `tests/test_language_frameworks.py` covers C# (`[Fact]`, `[Theory]`), Java (`@Test`), Rust (`#[test]`, `#[tokio::test]`), Swift (`@Test`), and Go module-aware import resolution.
- **Query pagination hard bounds**: `limit` is enforced server-side (max 1000) for all list-returning tools.
- **`risk_map` `working_tree` parameter**: When `working_tree=true`, untracked code files are included in risk scoring. New files with zero commits and zero test coverage receive a `new_file_boost` of 0.5 so they surface in rankings instead of being invisible.
- **`risk_map` missing-file warning**: When untracked files exist but `working_tree=false`, `_meta.warnings` includes a message indicating how many files were excluded from scoring.
- **`test_gaps` working-tree elevation**: Gaps from untracked files now sort to the top of the list when `working_tree=true`, preventing the `limit` parameter from cutting them off.
- **`suggest_tests` / `diff_impact` directory-aware stem matching**: Same-directory tests (e.g. `tests/services/X.test.js` for `src/services/X.js`) are strongly preferred over fuzzy substring matches.
- **`diff_impact` expanded working-tree fallback**: Static import scan and stem-match fallback now apply to ALL changed files (including newly staged files), not just untracked ones.
- **`diff_impact` stale-DB detection**: Returns `{"status": "stale_db", "file_path": ..., "hint": "chisel analyze"}` when changed files are not present in the database, instead of silently returning empty results.
- **`suggest_tests` auto-fallback**: When a file has no DB test edges and no static import edges, `suggest_tests` now automatically falls back to stem-matching across all known test files (previously required `fallback_to_all=True`). This makes the tool self-healing for newly tracked or newly created files.
- **`triage` `working_tree` passthrough**: `tool_triage()` now forwards `working_tree` to `risk_map` and `test_gaps`, so composite triage calls include untracked files.
- **`start_job` / `job_status` progress tracking**: Background jobs now report `progress_pct` (0–100). `job_status` includes this field; `start_job` updates it during long-running `analyze`/`update` operations.
- **Heuristic edge backfill during `analyze`/`update`**: After edge discovery, test files that still have no test edges get filename-based heuristic edges automatically created via `_backfill_heuristic_edges()`. This improves coverage for projects where static dependency extraction misses test-to-source links.
- **Project fingerprint**: `analyze` stores the canonical project root in `meta.project_fingerprint`. Subsequent `suggest_tests` / `diff_impact` calls warn when the DB was created for a different project path, preventing accidental cross-project analysis reuse.
- **Git warnings in `analyze`/`update`**: When git is unavailable, the returned stats dict includes `git_warning` so agents know churn/blame/coupling will be missing.
- **MCP timeout hints**: `tool_analyze` and `tool_update` now include a `hint` recommending `start_job` for large repos.

### Changed

- **Risk formula**: Added `new_file_boost` (0.0 or 0.5) to both `compute_risk_score` and `get_risk_map`. Files with no git history and no tests score ~0.75 instead of ~0.25.
- **Coupling formula**: Import-graph coupling is now first-class. Changed from `max(cochange, cochange + 0.25 * import)` to `max(cochange, import, 0.5*cochange + 0.5*import)` in `tool_coupling`, `compute_risk_score`, and `get_risk_map`. In single-author/low-commit repos, import coupling now dominates instead of being a minor boost.
- **`risk_map` defaults**: Changed default `coverage_mode` from `"unit"` to `"line"` and default `proximity_adjustment` from `False` to `True`, so coverage gaps are graduated by default.
- **`test_gaps` static-import filter**: Now only removes files with NO DB test edges at all. Previously, a file with partial DB coverage could be incorrectly excluded from gaps just because a static import existed.

### Fixed

- **`storage.py` SQLite concurrency stability**: Restored `with self._conn as conn:` wrappers in `_fetchall`, `_fetchone`, `_execute`, and `_executemany` to prevent indefinite implicit-transaction hangs in background job threads.
- **`risk_map` crash with `working_tree=true`**: Fixed `KeyError: 'heuristic'` when heuristic test edges exist (created by `_backfill_heuristic_edges`) by adding `"heuristic"` to `edge_type_counts` in both `compute_risk_score` and `get_risk_map`.
- **`suggest_tests` timeout on working-tree files**: Added `StaticImportIndex` caching to `ImpactAnalyzer` and a fast-path in `tool_suggest_tests` that skips the expensive static index build when there are no DB edges for a working-tree file, falling back directly to stem-matching.
- **`diff_impact` timeout under working-tree load**: `StaticImportIndex` is now reused via cache, and `tool_diff_impact` only performs static import scanning on tracked changed files, using stem-matching for untracked files to avoid timeouts with many uncommitted files.
- **`storage.py` read-only transaction error**: `_fetchone()` and `_execute()` no longer use `with self._conn as conn:` for reads, which caused `sqlite3.OperationalError: cannot commit - no transaction is active` when SQLite implicitly opened no transaction for SELECT queries.

## [0.8.2] - 2026-04-10

### Added

- **`diff_impact` `working_tree` parameter**: Performs full static import scanning for untracked files via `StaticImportIndex`, finding tests that import new files by path. CLI: `chisel diff-impact --working-tree`. MCP: `working_tree: true`. Previously only `suggest_tests` supported this.

### Changed

- **Single-author co-change threshold halving**: When all commits have one distinct author, the adaptive coupling threshold is halved (`max(1, threshold // 2)`) so solo developer commit patterns surface coupling signal instead of universal 0.0. Author count stored in `meta.distinct_authors`.
- **Coverage gap granularity**: `_quantize_gap` increased from 4 steps (0.0/0.25/0.5/0.75/1.0) to 20 steps (0.05 increments) for finer differentiation between partially-tested files.
- **Proximity adjustment scope**: `proximity_adjustment` now applies to any file with `coverage_gap > 0.0`, not just completely untested files. Partially-tested files imported by tested code receive proportional credit.
- **Risk reweighting threshold**: `apply_risk_reweighting()` triggers on 2+ uniform components or any zero-valued uniform component (provably absent data). Previously required 3+, meaning single-author projects with coupling=0.0 and test_instability=0.0 never got reweighted, diluting risk scores by ~40%.

## [0.8.0] - 2026-03-31

### Added

- **Variable taint tracking for JS/TS**: Regex-based tracking of `const/let/var X = './path'` assignments resolves `require(variable)` calls. Known variables upgrade to `tainted_import` (confidence=1.0); unknown variables remain `dynamic_import` (confidence=0.3). `test_mapper.py`: `_JS_VAR_ASSIGN_RE`, `_JS_SIMPLE_ASSIGN_RE`, updated `_extract_js_deps()`.
- **`shadow_graph` in `stats`**: `tool_stats()` now returns a `shadow_graph` dict with `total_edges`, `call_edges`, `import_edges`, `dynamic_import_edges`, `eval_import_edges`, `tainted_import_edges`, and `unknown_shadow_ratio`. `storage.py`: `get_edge_type_counts()`.
- **Per-file dynamic risk fields in `risk_map`**: Each entry now includes `shadow_edge_count`, `dynamic_edge_count`, `unknown_require_count` (via `new Function()` pattern scan in JS/TS files), and `hidden_risk_factor`. `impact.py`: updated `compute_risk_score()` and `get_risk_map()`.
- **`coverage_depth` in risk formula**: New 6th component — `min(distinct_covering_tests/5, 1.0)` — with weight 0.10. `test_instability` weight reduced from 0.10 to 0.05. Risk formula: `0.35*churn + 0.25*coupling + 0.15*coverage_gap + 0.10*coverage_depth + 0.10*author_concentration + 0.05*test_instability + hidden_risk_factor`.
- **`hidden_risk_factor`**: Additive uplift (0–0.15) from dynamic/eval import edge density: `min(dynamic_edge_count/20, 1.0) * 0.15`. Computed separately from the 6-component reweighting system.
- **Confidence-weighted edges**: Edge weights now blend `proximity * sqrt(confidence)` so low-confidence dynamic requires contribute proportionally less to impact scores. `test_mapper.py`: `build_test_edges()`.
- **`unknown_require_count`**: Count of `new Function(` patterns in JS/TS source files, indicating potential `eval`-based module loading. Surface-level heuristic for risk assessment.
- **3 new glossary entries**: "Dynamic require() detection", "Shadow graph", "Require confidence score" (`wiki-local/glossary.md`).

### Changed

- **`_BASE_RISK_WEIGHTS`** (`risk_meta.py`): Updated to 6-component weights reflecting new formula.
- **`docs/CUSTOM_EXTRACTORS.md`**: Completely rewritten with comprehensive JS/TS tree-sitter extractor showing scope-aware variable tracking and `tainted_import` resolution.
- **`docs/LLM_CONTRACT.md`**: Dynamic require table now includes `tainted_import`; added `risk_map dynamic-risk fields` section documenting `hidden_risk_factor`, `shadow_edge_count`, `dynamic_edge_count`.
- **`wiki-local/spec-project.md`**: Updated risk formula, test edge weighting section now mentions variable taint tracking and shadow graph.
- **`CLAUDE.md`**: Updated risk formula bullet with correct weights, `coverage_depth`, and `hidden_risk_factor`.

### Fixed

- **`risk_map` reweighting**: Now correctly handles 6 components (was 5) when 3+ are uniform across files.

## [0.6.5] - 2026-03-27

### Added

- **`CHISEL_BOOTSTRAP`**: optional dotted import path loaded at `ChiselEngine` startup (`chisel/bootstrap.py`) so users can call `register_extractor()` without forking the CLI. Tree-sitter / other parsers remain **user-installed** — Chisel stays stdlib-only.
- **`docs/CUSTOM_EXTRACTORS.md`**: full guide for `register_extractor`, bootstrap env, and optional third-party parsers.
- **`examples/chisel_bootstrap_example.py`**: commented template for copy-paste.
- `tests/test_bootstrap.py` for bootstrap loading.

### Documentation

- Cross-links from README, CONTRIBUTING, CLAUDE, `docs/ZERO_DEPS.md`, COMPLETE_PROJECT_DOCUMENTATION, ARCHITECTURE.

## [0.6.4] - 2026-03-27

### Added

- **Import-graph test impact**: `get_impacted_tests` / `suggest_tests` walk undirected static import edges to suggest tests that cover **reachable** modules (e.g. facade tests for inner modules). `storage.py`: `get_importers()`, `get_imported_files()`.
- **`tool_coupling`**: Numeric `cochange_coupling`, `import_coupling`, `effective_coupling`, plus breadth counts — import coupling stays visible in solo / low-commit repos.
- **Risk breakdown**: `coverage_fraction` alongside quantized `coverage_gap` in `compute_risk_score` and `get_risk_map`.
- **`diff_impact`**: On git failure, returns `status: "git_error"` with `message`, `project_dir`, and `hint` (never a silent empty list). CLI prints hint; `next_steps` suggests fixing project directory.

### Changed

- **Docs**: README, CLAUDE, ARCHITECTURE, COMPLETE_PROJECT_DOCUMENTATION, `wiki-local/spec-project.md`, CONTRIBUTING — agent-first, solo maintainer, multi-agent session positioning; MCP tool specs updated (22 tools, `triage`, locks, `next_steps`).
- **`schemas.py`**: Tool descriptions for `analyze`, `update`, `suggest_tests`, `coupling`, `diff_impact`.

## [0.6.3] - 2026-03-24

### Added

- **Empty-state detection**: All 11 query tools (`risk_map`, `test_gaps`, `stale_tests`, `churn`, `coupling`, `impact`, `suggest_tests`, `ownership`, `who_reviews`, `history`, `diff_impact`) now return a structured `{"status": "no_data", "message": "...", "hint": "chisel analyze"}` response when no analysis data exists, instead of silently returning `[]`. `tool_stats` includes a `hint` key when all counts are zero.
- `storage.py`: `has_analysis_data()` — cheap `SELECT 1 FROM code_units LIMIT 1` check.
- `engine.py`: `_NO_DATA_RESPONSE` constant and `_check_analysis_data()` helper. Write tools (`analyze`, `update`, `record_result`) are unaffected.
- `cli.py`: `_is_no_data()` helper — CLI prints the warning message instead of passing the dict to list formatters.
- 18 new tests: empty-state detection across engine (6), storage (2), CLI (7), limit pass-through (1), plus 2 updated existing tests.
- 567 tests pass (up from 553)

## [0.6.2] - 2026-03-22

### Fixed

- `git_analyzer.py`: Diff lines containing tabs in `git log -L` output were misidentified as numstat entries, causing `ValueError` crash on non-numeric fields. Now validates fields are digits or `-` before `int()` conversion. Found via Grafana stress test (21k files).

### Changed

- `engine.py`: Unit-level churn (`git log -L` per function) is skipped when the repo exceeds 2,000 code files (`_UNIT_CHURN_FILE_LIMIT`). Each function spawns a subprocess, making it O(n×m) — impractical for large monorepos. File-level churn is always computed.
- Stress tested on Grafana: 14,334 code files, 62,379 code units, 22,155 test edges in ~3 minutes. `risk_map` for 14k files in 0.8 seconds.
- 553 tests pass, no regressions

## [0.6.1] - 2026-03-22

### Fixed

- `ast_utils.py`: `_strip_strings_and_comments` now tracks multi-line `/* */` block comment state across lines — braces inside multi-line comments were being counted, potentially returning wrong block end positions in C/C++/Java/Go/Rust/etc.
- `metrics.py`: Removed dead `Z`-suffix workaround in `_parse_iso_date` — `fromisoformat` handles `Z` natively since Python 3.11

### Changed

- Minimum Python version bumped from 3.9 to 3.11 (Python 3.9 is EOL, 3.10 EOL October 2026)
- `_strip_strings_and_comments` now returns `(cleaned_line, in_block_comment)` tuple for state propagation
- CI matrix updated from 3.9-3.13 to 3.11-3.14
- Removed 3.9 and 3.10 classifiers from pyproject.toml

### Added

- Tests for `tool_record_result` and `tool_stats` at engine integration level (were only tested via CLI mocks)
- Tests for `--limit` / `limit` parameter: CLI `_limit()` helper, CLI command truncation, MCP server pass-through
- Tests for multi-line block comment handling (6 tests)
- 553 tests pass (up from 540)

## [0.6.0] - 2026-03-22

### Added

- **Pluggable AST extractors**: `register_extractor(language, fn)` lets users override built-in regex extractors with tree-sitter, LSP, or other backends. `unregister_extractor()` reverts to built-in. `get_registered_extractors()` for introspection. Custom extractors checked before built-ins in `extract_code_units()`. Zero new dependencies.
- **Batch SQL queries**: 5 new `get_*_batch()` methods in `storage.py` for edges, code units, co-changes, churn stats, and blame. `_chunked()` helper splits large batches to stay under SQLite's variable limit.
- **Process-level read locks**: All read tool methods in `engine.py` now acquire `_process_lock.shared()` + `lock.read_lock()`. Write tools (`record_result`, `analyze`, `update`) acquire `_process_lock.exclusive()` + `lock.write_lock()`. Concurrent reads from multiple processes are now safe.
- **Cross-platform ProcessLock**: `project.py` uses `fcntl.flock` on Unix and `LockFileEx`/`UnlockFileEx` via ctypes on Windows. Both support shared and exclusive locks.
- 18 new tests: extractor registry (6), batch queries (7), process lock (3), engine lock wiring (2)

### Changed

- `impact.get_risk_map()` rewritten to use batch queries — computes all risk scores in ~5 queries instead of N*5 (eliminates N+1 pattern)
- `ProcessLock._acquire()` takes `exclusive: bool` instead of a platform-specific lock type constant
- 540 tests pass (up from 522)

## [0.5.4] - 2026-03-22

### Fixed

- `engine.py`: Unhandled `OSError` when a file vanishes between scan and parse in `_parse_and_store_code_units()` — now gracefully skips the file
- `schemas.py`: All tool schemas shared a single mutable `_LIMIT_PROP` dict reference — mutation by any consumer would silently corrupt all schemas; now each schema gets its own copy
- `cli.py`: `record-result` without `--passed` or `--failed` silently defaulted to "passed" — the mutually exclusive group is now `required=True`
- `wiki-local/glossary.md`: Co-change coupling risk weight was listed as 0.3 (old formula) instead of current 0.25
- `wiki-local/glossary.md`: Tool dispatch table reference pointed to `mcp_server.py` instead of `schemas.py`

### Changed

- `engine.py`: Simplified `_detect_diff_base()` using `next()` with generator expression (replaces for-loop + early return)
- `engine.py`: Removed `pathlib.Path` import — replaced single `Path.read_text()` usage with `open()` + error handling
- `ast_utils.py`: Removed unnecessary `getattr(node, "end_lineno", None)` guards — `end_lineno` is guaranteed on all AST nodes in Python 3.9+
- `ast_utils.py`: Removed redundant `lang is None` check in `extract_code_units()` — `None` is never a key in `_EXTRACTORS`
- `git_analyzer.py`: Used walrus operator in `get_changed_files()` to eliminate double `.strip()` call per line
- `storage.py`: Simplified `_normalize_unit_name` from explicit `if is not None` to `or ""`
- `impact.py`: Replaced loop-building-a-set with set comprehension in `get_risk_map()`
- `test_mapper.py`: Converted `extract_test_dependencies()` from instance method to `@staticmethod` with dispatch dict (replaces 11-branch if-chain)
- `test_mapper.py`: Uses `normalize_path()` from `project.py` instead of `os.path.relpath()` — ensures consistent forward-slash paths across platforms
- `pyproject.toml`: Added Python 3.14 classifier
- Updated all documentation: `COMPLETE_PROJECT_DOCUMENTATION.md`, `CLAUDE.md`, `CHANGELOG.md`, `LLM_Development.md`, glossary, spec-project
- 522 tests pass, no regressions

## [0.5.3] - 2026-03-22

### Fixed

- `mcp_stdio.py`: Moved chisel imports above the optional `mcp` try/except block to fix ruff E402 (module-level import not at top of file) — CI was failing on Python 3.11

## [0.5.2] - 2026-03-22

### Fixed

- `metrics.py`: Fragile tuple default `(None,)` in `compute_co_changes()` changed to `(None, None)` for consistency with the 2-element tuple structure
- `wiki-local/glossary.md`: Stale 4-component risk formula updated to current 5-component formula (0.35/0.25/0.2/0.1/0.1 with test_instability)
- `CLAUDE.md`: Corrected CLI subcommand count from 18 to 17

## [0.5.1] - 2026-03-22

### Fixed

- `storage.py`: Added missing index `idx_test_edges_test` on `test_edges(test_id)` — `get_edges_for_test()` and `delete_test_edges_by_test()` were doing full table scans
- `cli.py`: Unused `result` parameter in `cmd_record_result` formatter renamed to `_result`
- `cli.py`: Removed misleading "(default)" from `--passed` help text
- `ast_utils.py`: Bare `list` and `dict` type hints replaced with generic forms (`list[str]`, `dict[int, str]`)

## [0.5.0] - 2026-03-22

### Added

- **Proximity-based edge weighting**: Test edges now carry weights (0.4-1.0) based on file-path proximity. Same directory = 1.0, sibling dirs = 0.8, shared ancestor = 0.6, distant = 0.4. Reduces false positive edges from name collisions in multi-package projects.
- **Python import-path matching**: `from myapp.utils import foo` now matches specifically to `myapp/utils.py:foo` rather than any `foo` in any file. Falls back to name-based matching when import path doesn't resolve. New helpers: `_compute_proximity_weight()`, `_matches_import_path()` in `test_mapper.py`.
- **C# regex: nested generics and attributes**: `Dictionary<string, List<int>> Build()` and `[Test] public void Run()` now correctly extracted. Patterns handle `[Attribute]` prefixes and `<A<B>>` nesting.
- **Java regex: annotations and nested generics**: `@Override public void process()` and `Map<String, List<Integer>> build()` now correctly extracted. Patterns handle `@Annotation` prefixes.
- **Kotlin regex: extension functions**: `fun String.toSnake()` now extracts `toSnake` as the function name (was incorrectly extracting `String`). `inline` added to class modifiers.
- **C++ regex: template functions and destructors**: `template<typename T> void process(T)` and `void ~Foo()` now extracted. Nested template generics supported.
- **Swift regex: @attributes**: `@objc func setup()` and `@objc class Bridge` now correctly extracted.
- **Dart regex: factory constructors, getters/setters**: `factory Foo.fromJson()` and `String get name` now extracted.
- **PyPI publish workflow**: `.github/workflows/publish.yml` publishes to PyPI on tag push using OIDC trusted publishing.
- 63 new AST extraction tests for all 8 newer languages (C#, Java, Kotlin, C++, Swift, PHP, Ruby, Dart)
- 9 new edge weighting and import-path matching tests
- **spec-project.md**: Full rewrite — all 15 tools documented, all 12 languages in table, 18 CLI subcommands listed, test edge weighting section added

### Changed

- `test_mapper.py`: `build_test_edges()` now computes proximity-based weights instead of hardcoded 1.0
- `test_mapper.py`: `_extract_python_deps()` and `_extract_python_deps_regex()` now return `module_path` field for import-path matching
- 522 tests pass (up from 450)

## [0.4.1] - 2026-03-22

### Fixed

- `project.py`: Removed dead `self._fd = None` attribute on `ProcessLock` (never read or assigned after init)
- `storage.py`: Removed redundant `timeout=30` from `sqlite3.connect()` — the `PRAGMA busy_timeout=30000` already controls this and takes precedence
- `storage.py`: Simplified redundant condition logic in `get_direct_impacted_tests()` — early-return for empty list now groups naturally with the non-empty branch
- `mcp_server.py`: Negative `Content-Length` values no longer bypass validation (now rejected alongside zero)
- `metrics.py`: Fixed inaccurate docstring in `compute_churn()` that claimed "no file path filtering needed" when filtering is actually performed
- `mcp_stdio.py`: Added missing `logger.exception()` call in `call_tool()` — exceptions were silently swallowed with no server-side logging

### Changed

- `project.py`: Consolidated duplicated `exclusive()`/`shared()` lock methods into shared `_acquire(lock_type)` helper
- `project.py`: Uses `str.removeprefix("./")` instead of manual slicing (Python 3.9+)
- `engine.py`: `functions if functions else None` simplified to `functions or None`
- `test_mapper.py`: Extracted `_check_rust_test_content()` and `_check_cpp_test_content()` helpers; `parse_test_file()` now reuses them instead of duplicating detection logic
- `test_mapper.py`: `lang == "java" or lang == "kotlin"` changed to `lang in ("java", "kotlin")` for consistency
- `impact.py`: `suggest_reviewers()` caches parsed datetimes per author instead of re-parsing on every comparison and recency calculation
- `git_analyzer.py`: Uses walrus operator (`:=`) for regex matches in `_parse_blame_output()` and `_parse_diff_functions()`
- `wiki-local/spec-project.md`: Updated risk formula to current 5-component weights (was still showing old 4-component formula)
- `README.md`: Updated language and framework lists to include all 12 supported languages
- 450 tests pass, no regressions

## [0.4.0] - 2026-03-18

### Added

- `metrics.py` — extracted pure computation functions (churn, ownership, co-change) from `git_analyzer.py` into a standalone module with zero internal dependencies
- `schemas.py` — extracted tool JSON Schema definitions and dispatch tables from `mcp_server.py` into a shared module
- Co-change computation cap: commits touching >50 files are skipped (bulk operations are not meaningful coupling signals)
- Failure rate caching in `impact.py`: `get_risk_map` and `compute_risk_score` now fetch failure rates once instead of per-file, eliminating N redundant full-table scans
- 14 new tests (405 → 419): CLI output formatting for all 15 commands, metrics module tests, co-change cap verification
- `_fetch_failure_rates()` public helper for pre-fetching test instability data
- `_fmt_kv()` and `_fmt_list()` formatter factories in CLI for consistent output
- PyPI-ready metadata: classifiers, keywords, project URLs, readme field
- README: MCP-first structure with Claude Code/Cursor config snippets, self-analysis example, 15-tool table, Stele ecosystem mention

### Changed

- `git_analyzer.py` now focused on git subprocess interaction only (517 → 319 LOC)
- `mcp_server.py` now focused on HTTP server logic only (504 → 226 LOC)
- `cli.py` consolidated via `_run_tool()` shared handler (485 → 403 LOC)
- `ast_utils.py` uses `functools.partial` instead of 3 trivial wrapper functions
- `test_mapper.py` keyword blacklists converted from tuple to frozenset for O(1) lookup
- `test_mapper.py` inline regex precompiled as module-level `_JS_NAMED_IMPORT_RE`
- `mcp_stdio.py` imports `_TOOL_SCHEMAS` from `schemas.py` instead of `mcp_server.py`
- `_test_instability()` accepts a pre-built failure rates dict instead of querying storage directly
- `compute_risk_score()` accepts optional `failure_rates` parameter for batch use
- Shared `storage` fixture moved from `test_impact.py`/`test_storage.py` into `conftest.py`
- `_make_args()` in test_cli.py now includes `limit=None` default
- Package name changed to `chisel-test-impact` for PyPI (bare `chisel` is taken)

### Fixed

- `storage.py`: `cleanup_orphaned_test_results` TOCTOU race — replaced two-step SELECT+DELETE with atomic `DELETE ... WHERE test_id NOT IN (SELECT id FROM test_units)`
- `storage.py`: `_init_database` misleading context manager around `executescript` (which auto-commits independently)
- `storage.py`: `upsert_churn_stat`/`get_churn_stat` used `or ""` which could coerce legitimate falsy values — changed to `if x is None`
- `engine.py`: `update()` discarded return value of `_parse_and_store_code_units`, making update stats incomplete vs `analyze()`
- `mcp_stdio.py`: `create_server()` leaked engine if `_configure_server()` raised — added try/except cleanup
- `mcp_server.py`: loop variables `_name`, `_schema` leaked into module namespace after schema injection loop
- `test_mcp_stdio.py`: orphaned duplicate section comment removed

## [0.3.2] - 2026-03-17

### Fixed

- `impact.py`: `changed_functions or None` silently converted empty list `[]` to `None`, causing `get_impacted_tests()` to return ALL tests instead of none when no functions changed
- `impact.py`: `get_risk_map(directory="src")` matched files like `src_backup/file.py` due to bare prefix check — now uses path-boundary-safe `startswith(dir + "/")`
- `cli.py`: `cmd_stale_tests` printed nonexistent `"reason"` field (always empty) instead of `"edge_type"`
- `mcp_server.py`: `ChiselMCPServer.stop()` did not set `self._engine = None` after close, inconsistent with `_httpd`/`_thread` cleanup
- `mcp_stdio.py`: `create_server()` leaked engine with no cleanup path — engine now stored as `server._engine`
- `git_analyzer.py`: `compute_churn()` crashed on malformed commit dates — added try-except consistent with `compute_co_changes()`
- `tests/test_cli.py`: 6 test mocks had wrong field names (`score` instead of `relevance`, `reason` instead of `edge_type`, missing required fields), masked by now-removed defensive fallbacks

### Changed

- `ast_utils.py`: Consolidated 3 near-identical brace-language extractors (`_extract_js_ts`, `_extract_go`, `_extract_rust`) into shared `_extract_brace_lang()` with per-language pattern tables
- `storage.py`: Deduplicated identical SELECT/JOIN clause in `get_direct_impacted_tests()` into local `base_sql` variable
- `cli.py`: Simplified all output handlers by removing defensive `.get("x", .get("y", ...))` fallback chains — data contracts from engine are well-defined
- `ast_utils.py`: Fixed misleading comment on `_py_block_end` return value

### Removed

- `cli.py`: `_print_result()` function — used only once, dict branch was unreachable dead code

## [0.3.1] - 2026-03-17

### Fixed

- `_parse_diff_functions` now extracts bare function names instead of full declaration lines, fixing function-level impact filtering that silently matched nothing
- `cmd_suggest_tests` CLI handler read `item.get("score")` but `suggest_tests` returns key `"relevance"` — score always displayed as empty string
- `tool_churn` fallback returned all file churn stats even when a specific `unit_name` was requested and not found — now returns empty list
- All 10 CLI command handlers now use `with ChiselEngine(...) as engine:` to properly close SQLite connections
- `ChiselMCPServer.stop()` now calls `engine.close()` to release the SQLite connection
- Engine fixture in `test_engine.py` now uses `yield` + `close()` to avoid connection leaks

### Changed

- `impact.py` imports `GitAnalyzer` at module level instead of lazy import inside `get_ownership()`
- `build_test_edges` in `test_mapper.py` caches file contents to avoid re-reading the same file per test unit
- `engine.update()` calls `parse_log()` once instead of twice (once partial, once full)
- `extract_code_units` in `ast_utils.py` adds a `None` guard for the extractor lookup
- Simplified `test_cmd_serve_human` test (removed dead `_orig` import, unnecessary `sys.modules` clearing)

### Removed

- Dead code: `Storage.delete_test_units_by_file()` and `Storage.delete_edges_for_test()` (never called)
- Dead code: unreachable `framework == "rust"` branch in `TestMapper.detect_framework()`
- Dead code: unreachable `handler is None` guard in `cli.main()`
- Dead code: unused `_project_dir` and `_storage_dir` fields on `ChiselMCPServer`
- 334 tests (removed 2 tests for deleted methods, adjusted 3 test assertions)

## [0.3.0] - 2026-03-16

### Added

- `tool_ownership` returns blame-based authorship (`role: original_author`)
- `tool_who_reviews` returns commit-activity-based reviewer suggestions (`role: suggested_reviewer`)
- `tool_analyze` now accepts a directory parameter to scope code scanning
- `Storage.close()` for proper connection lifecycle management
- `_aggregate_blame_lines` helper to deduplicate blame aggregation logic
- `_SKIP_DIRS` shared constant in `ast_utils.py`, imported by `engine.py` and `test_mapper.py`
- 3 new tests (313 total)

### Fixed

- Redundant `compute_file_hash` call per code unit during analysis
- First-write-wins logic was dropping higher-score test edges in impact analysis
- `#` incorrectly treated as a comment character for JS/TS/Go/Rust in `_strip_strings_and_comments`
- `cli.main()` was discarding handler return values
- Go import parsing broke on aliased imports

### Changed

- Storage refactored to a single persistent SQLite connection (`check_same_thread=False`, WAL mode set once) instead of opening a new connection per method call
- `_TOOL_DISPATCH` in `mcp_stdio.py` now imported from `mcp_server.py` instead of duplicated
- `defaultdict` imports moved to module level in `impact.py`
- Blame header regex in `git_analyzer.py` compiled once at module level

### Removed

- Dead loop in `engine.py` (lines 98-102)
- Unused `_print_table` function in `cli.py`
- Unused imports across test files
- Dead `framework` parameter in `extract_test_dependencies`

## [0.2.0] - 2026-03-16

### Added

- MIT license (`LICENSE` file)
- `get_function_log()` using `git log -L :funcname:file` for per-function commit history
- Unit-level churn stats wired into `engine.analyze()` so each function gets its own churn score alongside file-level stats

## [0.1.0] - 2026-03-16

### Added

- SQLite persistence layer with WAL mode (9 tables)
- Multi-language AST extraction for Python, JavaScript, TypeScript, Go, and Rust
- Git log and blame analysis via subprocess
- Test file discovery with framework detection (pytest, Jest, Go test, Rust `#[test]`, Playwright)
- Test-to-code dependency extraction and edge building
- Impact analysis with risk scoring
- Stale test detection
- Reviewer suggestion engine
- CLI with 12 subcommands (`analyze`, `impact`, `suggest-tests`, `churn`, `ownership`, `coupling`, `risk-map`, `stale-tests`, `history`, `who-reviews`, `serve`, `serve-stdio`)
- HTTP MCP server (`GET /tools`, `/health`, `POST /call`)
- stdio MCP server (requires optional `mcp` package)
- Read-write lock for concurrent access
- Incremental analysis via file content hashing
- 305 tests, zero external dependencies
