# Architecture

Chisel is a zero-dependency Rust program. `AGENTS.md` is the agent contract. `plan.md` records the layout and the rules that stay in force.

The crate exposes two binaries. `chisel` is `src/main.rs`. `chisel-mcp` is `src/bin/chisel-mcp.rs`. Both call `cli::entry`. When the program name is `chisel-mcp`, the entry inserts `serve-mcp` and speaks stdio MCP. `chisel serve` is HTTP only: `GET /health`, `GET /tools`, and `POST /call` on `127.0.0.1:8377`. There is no `/mcp` path.

## Flow

1. `analyze` lists code files through git (or a walk when ignored files are included), extracts units, and writes one snapshot.
2. Test files come from `looks_like_test` in `src/engine/mod.rs`. That is the only filename classifier. Rust files under a crate's `tests/` directory (the root crate's or a workspace member's, not `src/tests/`) are test files. Functions with a `#[test]`-family attribute are test units even inside a source file.
3. Edges are calls and imports from those test units to code units. Rust calls are resolved to the definitions they can reach (`src/engine/resolve.rs`); each edge records the owner type it went through. `suggest-tests`, `diff-impact`, `test-gaps`, and `risk-map` read the snapshot.
4. `update` recomputes changed files and reads the commits `analyzed_head..HEAD` (by date only for a snapshot without a recorded head), then records HEAD as `analyzed_head` (not for an update of one folder). A no-op update sets `edge_rebuild_skipped` and reads no history. `Engine::dispatch` runs `follow_head` (`src/engine/fresh.rs`) before a read tool: HEAD (read from `.git`) differs from `analyzed_head`, so the whole map is updated first (MCP: an `update` job waited for up to the first-use wait) and the reply carries `map_refreshed`, or `map_age` while it is still behind. Function churn and blame for the files in scope come from one `git log -p` stream (`src/history.rs`, driven by `src/engine/history_churn.rs`); files it cannot replay exactly fall back to `git log -L` per function and `git blame` per file.
5. `risk-map` and `test-gaps` skip paths that `looks_like_test` accepts. A source file that also holds `#[test]` functions stays in those answers. The test functions themselves are not listed as untested code.

## Modules

| Module | Responsibility |
|---|---|
| `src/cli.rs` | Flags, subcommands, `chisel run`, `chisel watch`. |
| `src/engine/analyze.rs` | Full and incremental scans, test units, edges. |
| `src/engine/query.rs` | Read tools: impact, suggestions, risk, gaps, triage. |
| `src/engine/selection.rs` | `diff_impact` extras: AGENTS.md `always-run` rules, paths a test reads (`reads`, detected at analyze), `run` commands per runner, the grouped summary past `limit`. |
| `src/engine/callers.rs` | Callers of changed functions, a few calls up, read from source at query time, for `diff_impact` `depth`. |
| `src/engine/resolve.rs` | Rust calls to definitions by type and path: owner types, receivers, std traits and methods; name-only matches at lower weight. |
| `src/engine/fresh.rs` | The map follows HEAD: `read_head`, `follow_head` (refresh before a read tool), `update_whole`, the `map_age` text. |
| `src/engine/overlay.rs` | `worktree_root`: an overlay of main's snapshot under `.chisel/overlays/<hash>/`, refreshed by `update` against that worktree. |
| `src/engine/issues.rs` | Issue capture, suspects, hunk-to-unit and hunk-to-test mapping, fix summaries. |
| `src/engine/rust_tests.rs` | The id of a cargo test the snapshot does not know yet: its module path followed from the crate root to the file that defines it. |
| `src/cargo.rs` | Cargo manifests: which crates a Rust test can reach (dependencies, dev-dependencies, workspace deps). |
| `src/engine/locks.rs` | Advisory lock rows in the snapshot. |
| `src/extract` | Python syntax units, brace-language units, import and call deps. `calls.rs` reads how a name is called (`Type::f`, `x.f()` and its receiver, `f()`, outside strings and comments) and `use` imports. `rust_items.rs` reads impl and trait blocks, struct fields and local variable types. |
| `src/syntax.rs` | Built-in Python and JavaScript syntax tree used by the scanners. |
| `src/store.rs` | One snapshot file. Write to a temp file, fsync, rename. |
| `src/git.rs` | Porcelain via `std::process`. A ref that starts with `-` is rejected. `worktree_tree` writes the working tree as a tree id through a private copy of the index. |
| `src/history.rs` | Parses one `git log -p -m -U0` stream and replays git's `-L` line ranges and blame over it. |
| `src/engine/history_churn.rs` | Runs the batched git calls for analyze and update; spawns `-L`/`blame` only for files the stream cannot replay. |
| `src/impact.rs` | Churn, coupling, coverage gap, risk score. |
| `src/json.rs` | Parser, serializer, Python-compatible rounding for scores. |
| `src/hash.rs` | SHA-256 for file content. |
| `src/http.rs` | The small JSON HTTP server. |
| `src/mcp.rs` | Stdio MCP. Newline-delimited JSON, and Content-Length when the client sends that. |
| `src/fswatch.rs` | OS change notification. `collect_files` is only compiled for the kqueue path. |
| `src/lock.rs` | Cross-process shared and exclusive locks. |
| `src/schemas.rs` | Tool list. Missing required arguments are `status: "error"`. |
| `src/next_steps.rs` | Hint rows attached to tool results. |

Shards are one snapshot each under `.chisel/shards/<shard>/`. Writes use the longest path prefix. Unscoped reads aggregate. Cross-shard test edges are written to the parent snapshot and overlaid for impact, suggestions, diff, risk coverage, and stale tests.

## Storage and git

`.chisel/store` is the snapshot. `test_results` rows are `{test_id, passed, recorded_at, duration_ms?, message?, platform}`. `test_passes` maps a test id to its last pass: `{commit, at, tree?, dirty?}`, where `commit` is HEAD when it ran, `tree` the git tree id of the working tree it ran against (uncommitted and untracked, not ignored, files included; the storage folder keeps the index's version) and `dirty` whether that tree differs from HEAD's. `tree` and `dirty` are absent outside git, on an unborn branch, or when git fails. `chisel migrate` reads a legacy `chisel.db` once and copies `test_results`. Other commands do not open it. `:memory:` and `file:` storage paths are rejected. `CHISEL_PROJECT_DIR` and `CHISEL_STORAGE_DIR` apply when the CLI flags are absent. Without a project, `cli::parse` takes the git root of the working directory (`engine::git_root`), and sets `no_project` outside any repository; `mcp::serve` then opens no engine and refuses calls without `project_dir`. `mcp::Projects` keeps one engine per repository a call names. Over MCP `Engine::call_budget` is set: `analyze`/`update` go through `run_bounded` (a job, waited for up to the budget) and `job_status` through `wait_job`.

Git is a subprocess. Locks are advisory records. They do not lock source files.

## Status

`no_data`, `no_changes`, `no_edges`, `git_error`, `stale_db`, `error`, `unsupported`, `auto_queued` (HTTP only), `building`; jobs answer `queued`, `running`, `completed`, `failed`, `cancelled`, `not_found`. `no_data` and `stale_db` exit 0. `error` and `git_error` exit 1. Usage errors exit 2.

Do not pip-install this project. Do not store analysis in SQLite. Do not add a crates.io dependency.
