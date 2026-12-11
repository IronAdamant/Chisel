# Agent playbook

Follow `AGENTS.md`. The product is the Rust binary `chisel`.

Storage is `.chisel/store`. Do not open `chisel.db`. Do not pass `:memory:` or `file:`. Do not pip-install Chisel. Do not use SQLite.

Call `analyze` on `no_data`. Call `update` or pass `auto_update` on `stale_db`. A commit needs no call: the next read refreshes the map (`map_refreshed`); `map_age` marks an answer from a map still behind HEAD. Pass `--json` and branch on `status`.

Status values: `no_data`, `no_changes`, `no_edges`, `git_error`, `stale_db`, `error`, `unsupported`, `auto_queued`.
