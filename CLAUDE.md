# Chisel

The product is the Rust crate in `src/`. Read `AGENTS.md` for how to call it and `ARCHITECTURE.md` for the module map.

Build with `cargo build --release`. The `chisel` binary is `src/main.rs`. The `chisel-mcp` binary is `src/bin/chisel-mcp.rs`. Both call the same entry point. Storage is the snapshot `.chisel/store`. Chisel does not open `chisel.db`. `:memory:` and `file:` storage paths are rejected.

Do not pip-install Chisel. Do not use SQLite as the store. `Cargo.toml` dependency tables stay empty. There is no `build.rs`.

`looks_like_test` in `src/engine/mod.rs` is the only test-file classifier. Rust files under a crate's `tests/` directory (root or `crates/a/tests/`, not `src/tests/`) are tests. `#[test]` functions are test units.

Status values: `no_data`, `no_changes`, `no_edges`, `git_error`, `stale_db`, `error`, `unsupported`, `auto_queued` (HTTP only), `building` (MCP first use), and for jobs `queued`, `running`, `completed`, `failed`, `cancelled`, `not_found`. `no_data` and `stale_db` exit 0. `error` and `git_error` exit 1. Usage errors exit 2. Over MCP `error`, `git_error`, `no_data`, `building`, `not_found` and a failed `job_status` are `isError`.

Read tools in `FIRST_USE_TOOLS` (`src/engine/mod.rs`) analyse a never-analysed project first. Hints name tools through `Engine::tool_name` / `mcp::name_tools` (`MEM_HARNESS_TOOL_PREFIX`) and never a tool outside the enabled groups (`tests/round3.rs` walks them). `chisel ready` is `src/ready.rs`. Read tools bring a map behind HEAD up to date first (`src/engine/fresh.rs`: `map_refreshed`, `map_age`); `update` records `analyzed_head`.

Rust call resolution is `src/engine/resolve.rs` (with `src/extract/rust_items.rs`); worktree overlays are `src/engine/overlay.rs`.
