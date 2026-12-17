# Chisel: Agent Guide (`v0.28.0`)

Single-file reference for AI coding agents working **in** or **with** `Chisel`.

## Purpose & single-owner role in the IronAdamant suite

Chisel (`v0.28.0`) is the suite's **test impact analyzer, blast-radius risk-tier policy engine, honest verification ledger, diff-suppression guard, warning-ceiling ratchet, and zero-token failure-issue tracker**. It ships as a single std-only Rust crate producing `chisel` and `chisel-mcp` (same program, auto-inserts `serve-mcp`) with zero third-party crates.

- **Owns:** Test-to-code call/import edges (`analyze`, `update`, `diff_impact`, `impact`, `suggest_tests`, `stale_tests`), `R0`/`R1`/`R2` risk tiers, 5-state `tool_ledger`, syntax-aware diff suppression guard (`suppressions` / `allows_with_reason`), monotonic `warning-ceiling` ratchets, test-count & skipped-test reporting (`chisel run` / `chisel capture`), 5-way failure taxonomy + `next_role` issue tracking (`issues`, `issue`, `trace`), Git churn/ownership/coupling/reviewers, and optional advisory file locks.
- **Does NOT own:** Full-text/BM25/HNSW codebase search (Stele Context), per-file `*.wiki.md` health & semantic journals (Wikifier), or multi-file step plans / sandboxed clean-copy verification / failure capsules (Trammel).
- There is no Python package in this tree; result parity checks use frozen JSON under `tests/fixtures/oracle`. Do not `pip`-install a package here. Do not follow `AGENTS.md` inside `lang_any_sample_project_for_testing_10k_monorep/` (that tree is a test fixture).

## Module & file architecture map

| Path | Responsibility |
|---|---|
| `src/lib.rs`, `src/main.rs`, `src/bin/chisel-mcp.rs`, `src/cli.rs`, `src/cli_text.rs` | Crate root, `chisel` / `chisel-mcp` binaries, CLI parsing/help, `run`, `watch`, `ready`, `capture`, `hook-install`, `warning-ceiling` |
| `src/mcp.rs`, `src/http.rs`, `src/schemas.rs`, `src/schemas_data.json`, `src/tool_groups.rs`, `src/next_steps.rs` | Stdio MCP (newline & Content-Length framing), HTTP API (`127.0.0.1:8377`: `GET /health`, `GET /tools`, `POST /call` — no `/mcp`), 29 tool schemas, 6 tool groups (`AGENTS.md` / `GEMINI.md` fallback + `CHISEL_TOOLS` / `CHISEL_DISABLE`), Mem-Harness-aware hints |
| `src/engine/mod.rs`, `analyze.rs`, `query.rs`, `fresh.rs`, `overlay.rs`, `locks.rs` | Engine dispatch, `looks_like_test`, full/incremental scans, read tools, automatic `follow_head` refresh (`map_refreshed` / `map_age`), `worktree_root` overlays (`.chisel/overlays/<hash>/`), advisory locks |
| `src/engine/selection.rs`, `callers.rs`, `polyglot_callers.rs`, `resolve.rs`, `rust_tests.rs` | `diff_impact` ranking tiers (`changed_test` > `direct` > `call_graph` > `sibling` > `co_change`), `guards` (`always_run` / `reads_source`), narrow `run` commands, Rust type/path call resolution, polyglot cross-file callers (Rust, C/C++, Python, TS/JS, Go) |
| `src/risk_tier.rs` | Deterministic `R0`/`R1`/`R2` blast-radius risk tier, `elevation_reasons`, and verbose `verification_contract` (`required_oracles`, `critic_blocking_scope`) |
| `src/suppress/` | Syntax-aware diff suppression guard (`suppressions[]` vs `allows_with_reason[]`) |
| `src/gate_checks.rs` | 5-state `tool_ledger` (`PASS` / `FAIL` / `NOT_INSTALLED` / `UNSUPPORTED_ENV` / `NOT_RUN`), monotonic `warning-ceiling` ratchet, public-symbol diff helpers |
| `src/engine/issues.rs`, `src/test_output.rs`, `src/capture.rs`, `src/run_cmd.rs` | Issue capture/dedupe/suspects/auto-close, 5-way failure taxonomy (`FailureClass`) + `NextRole` routing, 6-runner output & skipped-test parser, Claude & AGY (`--host agy` + transcript fallback) hooks, `chisel run` |
| `src/extract/`, `src/syntax.rs`, `src/cargo.rs` | Built-in extractors (Python, brace languages, Rust `#[test]`/`impl`/fields, imports/calls), Cargo workspace dependency scoping |
| `src/git.rs`, `src/history.rs`, `src/engine/history_churn.rs`, `src/impact.rs` | Git subprocess wrapper (`--no-optional-locks` + `GIT_OPTIONAL_LOCKS=0`, rejects `-`-prefixed refs), batched `git log -p` in-process `-L`/blame replay, 6-signal risk math |
| `src/store.rs`, `src/lock.rs`, `src/fswatch.rs`, `src/json.rs`, `src/hash.rs`, `src/velum/` | Atomic temp+fsync+rename `.chisel/store` snapshot, cross-process locks, OS file watch (inotify/kqueue/Windows), JSON & embedded Velum SHA-256 (`src/velum/crypto.rs`) |
| `tests/risk_tier_and_gates.rs`, `tests/taxonomy_and_callers.rs`, `tests/surface_contract.rs`, `tests/tool_groups.rs`, `tests/oracle_parity.rs` | Wave 2F contract tests, README/catalog parity, zero-deps lockfile guard, `agent-tools` doc guard, schema & oracle parity |

## Hard invariants (never violate)

1. **Zero third-party crates & Rust-only:** `[dependencies]`, `[dev-dependencies]`, and `[build-dependencies]` stay strictly empty, with zero non-Rust helper scripts added. `Cargo.lock` MUST contain strictly 1 `[[package]]` entry (`chisel` `0.28.0`), enforced by `tests/risk_tier_and_gates.rs`.
2. **Snapshot storage, read-side hygiene, never SQLite:** Snapshot is `.chisel/store` (`CHISEL_STORAGE_DIR` overrides). `chisel ready --json` reads `counts.json` + `.git` without creating files or taking locks, and reports `behind_commits` and `analysed_at`. Outside a git repo without `CHISEL_PROJECT_DIR` / `--project-dir` / `project_dir`, Chisel scans nothing and creates nothing (CLI exits 1, MCP returns `status: "error"`). `:memory:` and `file:` paths are rejected.
3. **Read-only Git lock hygiene:** Every read-only `git` command in `src/git.rs` MUST pass `--no-optional-locks` and `GIT_OPTIONAL_LOCKS=0` (`tests/taxonomy_and_callers.rs`). Any ref starting with `-` is rejected.
4. **Doc, schema & `agent-tools` parity:**
   - `README.md` MUST contain exact live strings `**29 MCP tools**`, `**6 groups**`, `**22 read-only**`, `**21 exposed**`, every group name in backticks, and all 29 MCP tool names in backticks (`tests/risk_tier_and_gates.rs`).
   - **CRITICAL (`tests/tool_groups.rs`):** BOTH `AGENTS.md` and `README.md` are compiled into `tests/tool_groups.rs` via `include_str!` and MUST contain ```` ```agent-tools ```` while parsing to `AgentLines::default()`! Always wrap every ```` ```agent-tools ```` example in a 4-backtick ```` ```markdown ```` fence!
   - `tests/surface_contract.rs` enforces `tools/list` size `< 18,800` bytes, distinct descriptions `<= 260` chars, non-empty arg descriptions, and snapshot-contract wording (no `"database"`, `"sqlite3"`, `"pip install"`, etc.).
5. **Mem-Harness compatibility:** Mem-Harness default profile disables `locks,start_job,optimize_storage` (21 exposed tools); never break those group/tool names (`tests/risk_tier_and_gates.rs`).

## Verification & gate schemas

- **Risk Tiers (`src/risk_tier.rs`):** Emitted on `diff_impact`, `risk_map`, and `triage`:
  - `risk_tier`: `"R0"` | `"R1"` | `"R2"`.
  - `elevation_reasons`: plain-words triggers (omitted on default `diff_impact` when empty).
  - `verbose: true` (`--verbose`) on `diff_impact` adds `verification_contract: {required_oracles, critic_blocking_scope: {sanitizers_required, gate_redteam_required, block_on_medium_findings, max_fix_rounds}}` and `tool_ledger`.
- **5-state `tool_ledger` (`src/gate_checks.rs`):** Array of `{tool, status, evidence}` where `status` is strictly `"PASS"` | `"FAIL"` | `"NOT_INSTALLED"` | `"UNSUPPORTED_ENV"` | `"NOT_RUN"`.
- **Diff-Scoped Suppression Guard (`src/suppress/`):** Emitted on `diff_impact` as `suppressions: [{file, line, kind, text}]` (always present when a diff was read; `kind` in `test_skip`, `lint_allow`, `lint_comment`, `hook_bypass`, `secret_scan_allow`), plus `allows_with_reason` (omitted when empty; capped at 20 with `allows_with_reason_total` when larger) for Rust `#[allow(...)]` / `#[expect(...)]` with `reason = "..."`. Iterator `.skip(`, `skip_while`, `step_by`, strings, comments, and prose are never flagged.
- **Checkout & freshness metadata:** `diff_impact` emits `checkout`, `base_ref`, and `head`. When any read tool answers from a map behind HEAD, it emits `behind_commits`, `analysed_at`, and `map_age` (plus `auto_update_job_id` while a background refresh runs). `ready --json` emits `behind_commits` and `analysed_at`.
- **Monotonic Warning Ceiling (`chisel warning-ceiling --scope NAME [--count N] [--json]`):** Initializes ceiling if absent, ratchets downward on reduction, and exits 1 when observed warnings exceed the ceiling.
- **5-Way Failure Taxonomy (`src/engine/issues.rs`):** Every issue row (in `issues` with `all=false` or `all=true`, and `issue`) includes:
  - `failure_class`: `"deterministic_regression"` | `"intermittent_flake"` | `"mutation_survivor"` | `"slo_regression"` | `"harness_or_fixture_defect"`.
  - `next_role`: `"builder"` | `"runner"` | `"debugger"` | `"coordinator"` | `"human"`.
- **Test Counts & Skipped Tests (`src/test_output.rs`, `src/run_cmd.rs`):** Parses `executed`, `passed`, `failed`, `skipped`, `skipped_tests` (up to 10 names), and `skipped_more` across cargo test, pytest, Jest, Vitest, go test, and node:test. Exits 1 when `executed == 0`; green runs with skipped tests exit 0 by default and exit 1 under `--strict-skips`.
- **Polyglot Callers (`src/engine/polyglot_callers.rs`):** Cross-file transitive caller resolution for Python, TS/JS, and Go alongside Rust and C/C++.
- **AGY Hooks & `GEMINI.md` Fallback:** `chisel capture --hook` parses AGY `PostToolUse` `toolCall` payloads (`run_command`, reading `transcript.jsonl` / `transcript_full.jsonl` when truncated); `chisel hook-install --host agy [--write]` targets `.agents/hooks.json`; `src/tool_groups.rs` falls back to `GEMINI.md` when `AGENTS.md` is absent.

## Calling contract & status codes

CLI agents pass `--json` and branch on `status` (exit codes alone are insufficient: `no_data` and `stale_db` exit 0; `error` and `git_error` exit 1; usage errors exit 2).

| Status | Meaning |
|---|---|
| `no_data` | Analyzed, zero supported code files found (first read auto-analyzes; MCP sets `isError`) |
| `building` | First analysis still running past MCP wait (`isError`); call `job_status {job_id}` once, then retry |
| `running`, `queued` | `analyze`/`update` returned early (`waitSeconds` / `CHISEL_MCP_WAIT_SECS`); call `job_status {job_id}` |
| `no_changes` / `no_edges` | Empty diff / no edges to evaluate for stale tests |
| `git_error` | Git failed (`error`, `cwd`, `project_dir`) |
| `stale_db` | Snapshot behind worktree (`update` or `auto_update`) |
| `error` / `unsupported` | Bad arguments or unknown shard / unsupported operation (e.g. `worktree_root` with shards) |
| `auto_queued` | HTTP server only: `force` analyze on >300 files queued as a job |

### Core behavior & scale rules

- **Auto-analyze & follow-HEAD (`0.26`–`0.27`):** Read tools (`diff_impact`, `suggest_tests`, `impact`, `test_gaps`, `risk_map`, `stale_tests`, `triage`, `stats`, `churn`, `ownership`, `coupling`, `history`, `who_reviews`, `trace`) analyze an un-analyzed project (`analyzed_first`) and refresh snapshots behind HEAD (`map_refreshed`; or `map_age` + `auto_update_job_id` if still running or `auto_update: false`). `chisel ready --json` reads `counts.json` + `.git` without creating files (`state`: `ready`, `empty`, `missing`, `building`, `damaged`).
- **`diff_impact` scope & ranking:** On `main`/`master`, diffs uncommitted work against HEAD; on a branch/detached HEAD, diffs since merge-base with `main`/`master`. `since` scores merge-base..working-tree; `ref` diffs directly against `ref`. Ranking tiers: `changed_test` > `direct` > `call_graph` (`depth` 1–3, default 2) > `sibling` > `co_change`. Guard tests go in `guards` (`always_run` / `reads_source`). `run` emits narrow runner commands (past 30 test names, drops names and sets `run_note`); past `limit` (default 50), summarizes by Cargo package or folder in `groups`.
- **Evidence & issues:** `record_result` stores `tree`, `dirty`, `platform`, `message`, returns `evidence` (`chisel:.chisel/store#test:<id>` for Adsertio), opens/updates issues on failure, and closes them on pass (a pass on the same tree marks `flaky`). `diff_impact` emits `tested_on_tree` and `not_run_on_tree`; `stats` supports `not_passed_since` and `not_run_on`.
- **Worktrees:** Read tools accept `worktree_root` (CLI `--worktree`), overlaying changed files under `.chisel/overlays/<hash>/` without mutating main's snapshot or the worktree's git index. Writes (`record_result`, locks, jobs, captured issues) always go to main's snapshot.
- **Scale & sharding:** Per-function churn/blame replay from one `git log -p` stream (`src/history.rs`); above 2,000 code files skips per-function churn (`unit_churn_skipped`). `auto_update` runs inline up to 50 changed files (`CHISEL_AUTO_UPDATE_LIMIT`); above that, spawns a background `update` job (`auto_update_skip_reason: "too_many_changed_files"`). Shards (`CHISEL_SHARDS` / `.chisel/shards.toml`) store per-shard snapshots under `.chisel/shards/<shard>/` with cross-shard test edges in parent `.chisel/store`.
- **Custom extractors:** `CHISEL_EXTRACTOR` / `CHISEL_DEP_EXTRACTOR` (or `.chisel/extensions.toml` only with `--allow-repo-extractor` / `CHISEL_ALLOW_REPO_EXTRACTOR=1`, path constrained inside project). `CHISEL_BOOTSTRAP` is never imported as Python.
- **Mem-Harness (`MEM_HARNESS=1`):** Prefixes hints/summaries/`next_steps` with `MEM_HARNESS_TOOL_PREFIX`, omits standalone setup advice, and treats cwd as the project even outside git.

## Choosing groups

Agents pick Chisel's MCP tool groups per project with an `agent-tools` block in the project's root `AGENTS.md` (or `GEMINI.md` fallback when `AGENTS.md` is absent):

````markdown
```agent-tools
chisel: disable locks, history
```
````

| Group | What it is for | Turn it off when |
|---|---|---|
| `core` | `analyze`, `update`, `diff_impact`, `impact`, `suggest_tests`, `record_result`, `stats`, `job_status`, `cancel_job` | never (always on) |
| `risk` | `risk_map`, `test_gaps`, `triage`, `stale_tests` | you only need "which tests to run" |
| `history` | `churn`, `ownership`, `coupling`, `history`, `who_reviews` | you read `git log`/`git blame` yourself or another tool covers it |
| `maintenance` | `start_job`, `optimize_storage` | you never queue jobs without waiting or compact storage |
| `locks` | advisory file locks with `purpose` notes | single agent, or CoordinationHub/Trammel manages claims |
| `issues` | `issues`, `issue`, `trace` | no capture hook or `chisel run` is used |

`chisel: tools risk` keeps only `core` + `risk`. You can also add `chisel: always-run <paths> -> <tests>` lines in the same block. Changes live-reload via `notifications/tools/list_changed`; bad lines warn in `initialize` and `stats`; `CHISEL_TOOLS` / `CHISEL_DISABLE` override matching lines.

## Build, lint & test commands

```bash
cargo fmt --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --release --locked
cargo run --release --example benchmark_parity   # optional benchmark suite
```

## Safety & gotcha notes

- **Never put an unwrapped ```` ```agent-tools ```` block in this repo's `AGENTS.md` or `README.md`:** `tests/tool_groups.rs` embeds both files with `include_str!` and fails if `parse_agents_md` returns anything other than `AgentLines::default()`.
- **Composite scores are heuristics:** Always inspect `_meta.uniform_components` before relying on `risk_score`, and rely on deterministic `risk_tier` (`R0`/`R1`/`R2`) + `elevation_reasons` for policy gates.
- **Test filenames vs inline tests:** Test files are classified strictly by `looks_like_test` (`test_*.py`, `*_test.py`, `*.test.ts`, `*.spec.ts`, `*_test.go`, `*_test.rs`, crate `tests/*.rs` — not `src/tests/`). Rust `#[test]` / `#[tokio::test]` / `#[rstest]` / `#[test_case]` functions inside source files are recognized as test units without excluding their source file from `risk_map`/`test_gaps`.
- **Job timeouts & polling:** `job_status` blocks until completion by default (`waitSeconds: 0` polls once); do not busy-poll in a loop.
