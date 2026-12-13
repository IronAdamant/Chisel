# Chisel

Test impact analysis and code intelligence for AI coding agents. One std-only Rust binary, no crates, MIT licensed.

After an edit, an agent asks Chisel **which tests to run**, **which files are risky**, and **who knows this code**. Chisel answers from a graph of your code, your tests, and your git history, over MCP (Claude Code, Cursor, Windsurf, Cline) or a JSON CLI.

![Chisel analyzing a real project: risk map, churn, ownership, test gaps](docs/chisel-demo.png)

## Install

Download a binary for Linux (musl), macOS (arm64, x64), or Windows from [Releases](https://github.com/IronAdamant/Chisel/releases), check it against `SHA256SUMS`, put it on your `PATH` as `chisel`, and make sure `git` is installed. Or build it:

```bash
git clone https://github.com/IronAdamant/Chisel.git
cd Chisel
cargo build --release        # binary: target/release/chisel
```

On Windows without the MSVC Build Tools, build with the GNU toolchain: `cargo +stable-x86_64-pc-windows-gnu build --release`, adding `RUSTFLAGS="-C link-self-contained=yes"` if your MinGW is llvm-mingw.

## Use with Claude Code (MCP)

Add to `.mcp.json` in your project (or `~/.claude.json`):

```json
{
  "mcpServers": {
    "chisel": {
      "command": "chisel",
      "args": ["serve-mcp"],
      "env": { "CHISEL_PROJECT_DIR": "/path/to/your/project" }
    }
  }
}
```

Without `CHISEL_PROJECT_DIR` the project is the git root of the folder the client starts the server in. Started outside any git repository (a folder that holds many), the server indexes nothing: each call must pass `project_dir`, the absolute path of a repository, and one without it is refused at once. Any call may pass `project_dir`, so one server can answer for several repositories. Over MCP, `analyze` and `update` block until they are done (a large Rust workspace of 847 code files took 25 s) and return the result. Pass `waitSeconds` for an early answer: still running then, the reply has `status: "running"` and a `job_id`, and one `job_status` call waits until that job ends. `CHISEL_MCP_WAIT_SECS` caps every such wait for a client with a short call timeout. A job stops after `CHISEL_JOB_TIME_LIMIT_SECS` (six hours) and fails, saying so.

The snapshot goes to `<project>/.chisel/store` unless `CHISEL_STORAGE_DIR` says otherwise. Any stdio MCP client works the same way. `chisel serve --port 8377` is a separate JSON HTTP API (`GET /health`, `GET /tools`, `POST /call`), not an MCP URL.

The agent loop: `diff_impact` after each edit answers "which tests do I need to run for what I just changed" (grep finds names; Chisel knows which tests call the code you changed, and their callers) and gives the commands in `run`; run those tests, then `record_result` each one. Nothing to set up: the first read tool call on a project never analysed analyses it, then answers, and a read call after a commit brings the map up to HEAD before it answers (`map_refreshed` says so; `map_age` says how far behind an answer from an older map is), so `update` is rarely called by hand (over MCP it waits up to 90 s, `CHISEL_MCP_WAIT_SECS`; still running then, the reply is an error with `status: "building"` and the `job_id`, never an empty answer). After results are recorded, `diff_impact` says which reached tests have a result on this exact tree (`tested_on_tree`) and which do not (`not_run_on_tree`). A failure recorded becomes an issue; a pass on the same tree closes it as flaky, still listed by `issues`. Work in a git worktree? Pass `worktree_root` (CLI `--worktree`), or start the server inside the worktree: Chisel answers for that tree from the main checkout's snapshot. Committed work: `since: "main"`. When something needs doing, the response has a `status` (`building`: wait on its `job_id`; `stale_db`: call `update`), errors and not-ready answers are marked `isError`, and most responses suggest `next_steps`, naming only tools that are switched on. `chisel ready --json` says in one line whether Chisel can answer here now (a map behind HEAD is ready: the next read call refreshes it). The full calling contract is in [AGENTS.md](AGENTS.md). A ready-made Claude Code skill is in [skills/SKILL.md](skills/SKILL.md).

## CLI in 30 seconds

```bash
chisel analyze .                           # build the graph (once; read commands keep it at HEAD)
chisel diff-impact --json                  # tests touched by your changes (on a branch: since the merge-base with main)
chisel diff-impact --since main            # every change since main, committed or not
chisel diff-impact --worktree /path/to/wt  # the same, for another git worktree, from this checkout's snapshot
chisel suggest-tests src/engine/analyze.rs # ranked tests for one file
chisel triage                              # top risky files, untested code, stale tests
chisel run -- pytest tests/                # run tests, enforce denominator honesty, and record pass/fail
chisel warning-ceiling --scope lint --count 4 --json  # monotonic legacy warning burn-down ratchet
chisel ready --json                        # one line: can Chisel answer here now, and what to run if not
```

`chisel --help` lists every command and `chisel <command> --help` shows its flags. With `--json`, branch on `status`: `error` and `git_error` exit 1, a usage error (unknown command or flag) exits 2, everything else exits 0.

## MCP tools

Chisel exposes **29 MCP tools** across **6 groups** (**22 read-only** tools carrying `readOnlyHint: true`; **21 exposed** in the default Mem-Harness profile with `locks`, `start_job`, and `optimize_storage` disabled).

| Tool | Answers |
|---|---|
| `analyze`, `update` | Build or incrementally refresh the snapshot; they block until done (`waitSeconds` for an early `job_id`). `job_status` waits for a job and returns its result; `cancel_job` stops one; `start_job` starts one without waiting. |
| `diff_impact` | Which tests do I need to run for what I just changed? Tests you changed first, then tests that call the changed functions and tests of their callers (across Rust, C/C++, Python, TS/JS, and Go), ranked by how much of the change they reach. Guard tests and always-run rules come per test file in `guards`. `run` holds narrow commands. Also emits deterministic `risk_tier` (`R0`/`R1`/`R2`), `elevation_reasons`, `verification_contract`, diff-scoped `suppressions[]`, and a 5-state `tool_ledger`. `since` covers committed work. Once results are recorded, `not_run_on_tree` lists the reached tests with no result on this tree. |
| `impact`, `suggest_tests` | Which tests cover these files, ranked? |
| `triage`, `risk_map`, `test_gaps` | Where is risk: churn, coupling, coverage gaps, one-author code, flaky tests, plus deterministic `risk_tier` (`R0`/`R1`/`R2`), `elevation_reasons`, and `verification_contract`? |
| `churn`, `coupling`, `history` | How often does this change, and what changes with it? `coupling` with `branches` (CLI `--branches`): which files do two or more live branches change, since their merge-base with main (the files that conflict at every merge)? |
| `ownership`, `who_reviews` | Who wrote it, and who maintains it now? |
| `stale_tests` | Which tests point at code that no longer exists? |
| `record_result`, `stats`, `optimize_storage` | Feed results back (with a failure's message and the OS; every result keeps the git tree it ran against, a pass the commit too, so a pass on uncommitted work still matches once that work is committed; the reply carries `evidence`, the pointer an Adsertio claim takes as it is; a failure opens an issue), read counts and which tests have not passed since a commit or never ran on an OS, compact the snapshot. |
| `issues`, `issue`, `trace` | Which tests are failing (classified into 5 deterministic failure classes with `next_role` routing), what probably broke them, and what fixed them before. |
| `acquire_file_lock` and five more lock tools | Advisory locks with a `purpose` note so parallel agents see who is editing what. |

## Tool groups

Every MCP tool belongs to one group. When Chisel runs next to other tools that already cover a feature, switch that group off so its schemas stop taking context. `CHISEL_TOOLS` lists what to keep (groups or tool names, `all` allowed); `CHISEL_DISABLE` lists what to hide and is applied after it. `core` is always on. Empty values count as unset; with neither set, nothing changes. The CLI is not affected.

| Group | Tools | Overlaps with |
|---|---|---|
| `core` (always on) | `analyze`, `update`, `diff_impact`, `impact`, `suggest_tests`, `record_result`, `stats`, `job_status`, `cancel_job` | none |
| `risk` | `risk_map`, `test_gaps`, `triage`, `stale_tests` | none |
| `history` | `churn`, `ownership`, `coupling`, `history`, `who_reviews` | other suite tools' git history lookups |
| `maintenance` | `start_job`, `optimize_storage` | none |
| `locks` | `acquire_file_lock`, `release_file_lock`, `refresh_file_lock`, `check_file_lock`, `check_locks`, `list_file_locks` | Trammel step claims, CoordinationHub leases |
| `issues` | `issues`, `issue`, `trace` | none |

```json
"env": {"CHISEL_DISABLE": "locks,history"}
```

An unknown name, or `core` (or a core tool) in `CHISEL_DISABLE`, stops the server with exit code 2 and a one-line message listing the valid groups and tools. Calling a hidden tool returns an error that says which variable to change. No hint or `next_steps` entry names a hidden tool. In `tools/list`, tools that change nothing but Chisel's own rebuildable snapshot carry `"annotations": {"readOnlyHint": true}`: every reader, `analyze`, `update`, `job_status` and the lock checks; not `record_result`, `start_job`, `cancel_job`, `optimize_storage` or the lock writers.

Behind Mem-Harness (`MEM_HARNESS=1`), tool names in hints, summaries and `next_steps` carry `MEM_HARNESS_TOOL_PREFIX` (`chisel_diff_impact`), the instructions leave out standalone set-up advice, and the server's working directory is the project even when it is not a git repository.

### Choosing groups (for agents)

Write the choice into the project's root `AGENTS.md`; Chisel re-reads it on each request and tells the client when its tool list changes:

````markdown
```agent-tools
chisel: disable locks, history
```
````

Turn off `locks` when one agent works on the project or CoordinationHub/Trammel manages claims, `history` when you read git history yourself, `risk` when you only need which tests to run, `maintenance` when `analyze` is quick, and `issues` when no test-capture hook runs in the project. Bad names become warnings in the `initialize` instructions, never errors. Env vars override the file key by key. See [AGENTS.md](AGENTS.md#choosing-groups).

### Tests to always run

Some tests no call graph reaches: a guard that reads every file under `src/` and asserts on the text, a tool dispatched by its name. Name them in the same block, and `diff_impact` lists them in `guards` (`source: always_run`, one entry per test file) whenever a changed file matches:

````markdown
```agent-tools
chisel: always-run crates/app/src/**, scripts/*.py -> crates/app/tests/disk_guard.rs, crates/app/tests/tools.rs:catalog_lists_every_tool
```
````

Paths take `*` (one folder) and `**` (any depth). Tests are a test file (all its tests), a test id (`path:name`) or a test name. Chisel also finds guards that build a folder from `env!("CARGO_MANIFEST_DIR")` or read a file with `include_str!`, and lists them in `guards` as `reads_source` when that folder changes. A detected scope is dropped when it is the project root or a folder holding two or more Cargo packages (`crates/**`); a crate's own folders (`crates/a/src/**`) are kept. A test that reads wider needs a rule. A guard file whose tests are all named runs as `cargo test -p <package> --test <name>`.

## Issues and traceability

Chisel logs test failures as issues with no model tokens spent. A Claude Code `PostToolUse` hook pipes every test run the agent makes (cargo test, pytest, Jest, Vitest, go test, node:test) into `chisel capture`, which parses failing tests, records each result, and keeps one issue per distinct failure:

- **Dedupe:** test id plus the error with numbers, paths, addresses and times stripped. Repeats raise a count.
- **Suspects:** the code the failing test covers (its test edges) that changed since the test last passed, ranked by the size of the change, uncommitted edits, recency and churn, each with a one-line reason.
- **Auto-close:** when the test passes again the issue closes with the fixing commit (or `uncommitted`) and the files changed since it failed. The same failure later reopens it.

The hook prints nothing on success and one line for a new, reopened or fixed issue; it always exits 0 and does nothing in a project without a snapshot (run `chisel analyze` once). `chisel hook-install` prints the hooks and `chisel hook-install --write` merges them into `.claude/settings.local.json`:

```json
{"hooks": {
  "PostToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "chisel capture --hook"}]}],
  "SessionStart": [{"hooks": [{"type": "command", "command": "chisel issues --brief"}]}]
}}
```

The SessionStart line prints at most two lines, and only when issues are open. Agents read issues through the `issues` group: `issues` (compact rows, about 150 bytes each), `issue` (suspects, occurrences, excerpt, fix) and `trace` (what broke in a file or function and what fixed it). Without hooks, `chisel run -- <test command>` runs the tests and captures them the same way.

## How it works

1. **Scan.** `git ls-files` lists code. A built-in extractor (no tree-sitter) finds functions, classes, and tests in Python, JS/TS, Go, Rust, Java, Kotlin, C#, C/C++, Swift, PHP, Ruby, and Dart, and recognises pytest, Jest, Playwright, Go test, Rust `#[test]`, JUnit, xUnit, XCTest, PHPUnit, RSpec, gtest, and Dart test.
2. **Link.** Each test's imports and calls become edges to the code units they reach; in a Cargo workspace only units in crates the test's crate depends on. Rust calls resolve by type and path, not by name: `GlyphAtlas::new`, `self.atlas.clear()` and `let a = Atlas::new(); a.glyph()` reach that type's methods, `Default::default()` and std methods on unknown values reach nothing, and a rare name matched only by name weighs half. A closure or parameter the test binds itself is not a call, and `std::fs::write` is not the project's `write`. Imports between code files form a second graph that `diff_impact` walks for indirect hits, and it follows callers of the changed functions one or two calls up (`depth`, default 2).
3. **Mine git.** One `git log --numstat` and one `git log -p` stream give churn, co-change coupling, per-function history and authorship. Chisel replays git's own `-L` and blame rules over the stream instead of starting git once per function and per file.
4. **Store.** Everything lands in one JSON snapshot, `.chisel/store`, written atomically under a cross-process lock. `update` re-reads only changed files and the commits since the analysed HEAD; read tools run it themselves when HEAD has moved.
5. **Answer.** Queries read the snapshot, so most calls return in milliseconds; `diff_impact` also asks git what changed. Each hunk names the function or test whose lines it touches. A test reaching three changed functions ranks above one reaching a helper hundreds of tests call; past `limit` the rest is summarised per package with a command each.
6. **Worktrees.** With `worktree_root`, a copy of the snapshot under `.chisel/overlays/` is brought in line with that worktree (only files whose content differs are re-indexed) and answers for it; main's snapshot is never written. The reply adds `worktree` and `overlay_files`.

Scores are heuristics. Read `_meta.uniform_components` before trusting a composite risk score.

## More

- [AGENTS.md](AGENTS.md): statuses, environment variables, sharding, scale limits
- [docs/AGENT_PLAYBOOK.md](docs/AGENT_PLAYBOOK.md) and [docs/LLM_CONTRACT.md](docs/LLM_CONTRACT.md): how an agent should call Chisel
- [docs/CUSTOM_EXTRACTORS.md](docs/CUSTOM_EXTRACTORS.md): plug in your own extractor executable
- [docs/ZERO_DEPS.md](docs/ZERO_DEPS.md): why there are no crates
- [ARCHITECTURE.md](ARCHITECTURE.md): module map
- `chisel migrate path/to/chisel.db` copies recorded results from a Python-era SQLite database into the snapshot.

## Benchmarks

Timed on this machine: Linux 6.12.94+, 4 vCPUs, Intel Xeon, 15.6 GiB RAM, Rust 1.97.0, Python 3.12.3. Five runs per command. The figure is the median in milliseconds, with the minimum and maximum in parentheses. The small repo is a two-file Python sample. The large repo is the `django` package from django/django (about 1000 code files) plus 80 of its test modules, with history split into commits of at most 100 paths so a shallow-clone boundary commit does not pair every file with every other file. Peak RSS and the raw log are in [`scripts/benchmark_results.md`](scripts/benchmark_results.md). Reproduce with `cargo run --release --example benchmark_parity` (arguments at the top of [`examples/benchmark_parity.rs`](examples/benchmark_parity.rs)).

| Command | Python small | Rust small | Python large | Rust large |
|---|---:|---:|---:|---:|
| startup (`--help`) | 64.6 (63.4–73.4) | 0.3 (0.3–0.5) | 71.6 (64.7–76.1) | 0.4 (0.2–0.5) |
| cold analyse | 88.5 (86.7–93.9) | 8.0 (7.7–10.8) | 13692.5 (13542.5–14014.5) | 8034.2 (7627.3–8398.0) |
| warm analyse | 82.8 (80.7–89.8) | 2.3 (2.2–2.5) | 8646.5 (8604.2–8754.3) | 63.0 (61.3–77.9) |
| warm update | 71.0 (67.9–74.6) | 2.6 (2.2–2.6) | 146.4 (139.1–163.6) | 68.8 (65.3–71.2) |
| impact | 63.6 (63.0–66.2) | 0.6 (0.6–0.7) | 111.9 (106.5–113.3) | 45.4 (44.6–48.2) |
| suggest-tests | 64.3 (63.7–68.1) | 0.6 (0.6–0.7) | 125.9 (121.5–131.0) | 46.0 (44.6–51.9) |
| risk-map | 67.8 (65.9–75.4) | 0.7 (0.6–0.9) | 253.6 (233.9–261.0) | 57.5 (55.8–64.0) |
| test-gaps | 64.9 (63.2–69.7) | 0.6 (0.5–0.6) | 163.4 (161.9–180.5) | 73.1 (65.0–76.5) |
| triage | 65.8 (64.0–67.1) | 0.7 (0.6–0.8) | 254.4 (239.9–262.7) | 94.9 (93.3–97.5) |
| churn | 64.2 (62.9–66.6) | 0.6 (0.6–0.7) | 65.2 (64.4–69.0) | 48.8 (46.0–51.4) |
| coupling | 64.3 (63.3–65.5) | 0.6 (0.6–0.7) | 64.1 (63.3–66.1) | 47.7 (41.8–53.4) |
| stats | 64.8 (63.8–66.3) | 0.6 (0.5–0.6) | 67.4 (66.5–68.6) | 46.0 (45.0–51.0) |

On that large tree both snapshots have 829 test units, and the small sample has 1 on both sides. Rust is faster on every command in both trees.

## License

MIT
