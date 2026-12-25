# Chisel -- LLM Development Log

Chronological record of development activity on the Chisel project.

---

## 2026-12-26 -- 0.29.0 Velum v0.3.6 Core Subset Sync
- Synced embedded `src/velum/git_config.rs` (`d89ff66a293a9e75d1485fb6e32b1f891cdcfdd15b2ac82d3b8eff980af3d832`, 431 exec LOC) verbatim from verified `Velum 0.3.6` (full release stamp `b69971e0c5502ac9048d9025aab92a94e30da5690e5231939d9045734ce78e6d`, only `git_config.rs` changed vs `0.3.5`): picks up `MR2-S-15` UTF-8 BOM stripping, bare boolean `[core] autocrlf` & `[extensions] worktreeConfig` handling, main-worktree `.git/config.worktree` lookup, and pre-canonicalization component-wise symlink/reparse checks.
- Updated pinned hash and release references in `tests/velum_copy.rs`, `src/velum/mod.rs`, `src/lib.rs`, `COMPLETE_PROJECT_DOCUMENTATION.md`, and `wiki-local/` (`index.md`, `versions/v0.29.0-velum-0.3.6.md`).
- Verified `velum embed-check src/velum` (`OK (release=0.3.6 kind=subset files=10 stamp=b955977595059aa76cc4aabb2649dc7912bb663a1cbf34d569d543489b6b382e)`), `0` byte mismatches vs `Velum/src/velum_core/`, `Cargo.lock`=1 pkg, `cargo fmt --check`, `cargo clippy --locked --all-targets -j 2 -- -D warnings`, `cargo test --locked -j 2 -- --test-threads=4` (**310 passed, 0 failed, 1 ignored**), and release install SHA-256 parity (`chisel.exe` `53DE328B3802BFCB23A80D0FD4C0A4DC62A8F5C16E67F04031E7DC8C28B5A805`, `chisel-mcp.exe` `030CFC3C38472278A333D4CE1B20EC5877F58B99C1A9DDC471B4753B647D2F22`).

---

## 2026-12-25 -- 0.29.0 Velum v0.3.5 Core Subset Sync
- Synced embedded `src/velum/` subset (`compact.rs`, `crypto.rs`, `git_config.rs` [new], `git_union.rs`, `health.rs`, `json.rs`, `json_parse.rs`, `root.rs`, `stamp.rs`; custom subset `mod.rs` declaring `pub mod git_config;`) verbatim from verified `Velum 0.3.5` (full release stamp `07557f3db76bd8a1350d23b5189cfbb3136a6f2e07a838efa382ddf31ba08db1`): picks up `C2-E2E-1` pure-Rust local-first `core.autocrlf` lookup with symlink/reparse-safe Git-for-Windows `etc/gitconfig` fallback in `git_config.rs` + `git_union.rs`.
- Updated pinned hashes and release comments in `tests/velum_copy.rs`, `src/velum/mod.rs`, `src/lib.rs`, `COMPLETE_PROJECT_DOCUMENTATION.md`, and `wiki-local/` (`index.md`, `versions/v0.29.0-velum-0.3.5.md`).
- Verified `velum embed-check src/velum` (`OK (release=0.3.5 kind=subset files=10 stamp=216dbe3d11c7c558c205f2bf21d0a59792737be189063b1f208b272d136e9759)`), `cargo fmt --check`, `cargo clippy --locked --all-targets -j 2 -- -D warnings`, `cargo test --locked -j 2 -- --test-threads=4` (**307 passed, 0 failed, 1 ignored**), and release install SHA-256 parity (`chisel.exe` `2055FB593ADA5843C444E8903F5E197B59C430C21A74E6D7DDBE784B4604E1BE`, `chisel-mcp.exe` `58E31CDFE9AD19C17C78D5EC910201C9B77A73671F0DBA4C9FC091831A4456CA`).

---

## 2026-12-25 -- 0.29.0 Combined Suite #2 Remediation (`C2-E2E-1`, `C2-E2E-4`, `C2-CB-7`)
- Closed all three Chisel-owned Combined Suite #2 defects while leaving `src/velum/` verbatim at `0.3.4`, keeping `Cargo.lock` at 1 package, `0` TODOs, and all non-legacy `.rs` files `<500` executable LOC:
  - `C2-E2E-1` [P0] (`src/git_config.rs`, `src/git.rs`, `src/cli.rs`, `src/corpus_guard.rs`, `src/engine/overlay.rs`, `src/engine/query.rs`): Added pure-Rust Git INI `[core] autocrlf` parser and symlink/reparse-safe `<GitInstallDir>/etc/gitconfig` reader. On Windows when `GIT_CONFIG_NOSYSTEM=1` is set and the repository's local `.git/config` (resolving linked worktree `.git` file `gitdir:` + `commondir` and `config.worktree`) does not explicitly set `autocrlf`, Chisel passes `-c core.autocrlf=<val>` alongside `-c core.fsmonitor=false`, ensuring `chisel runner-gate` and `chisel verify-citation` emit exact `HEAD^{tree}` on standard Git-for-Windows CRLF checkouts while still honoring local `core.autocrlf=false` overrides.
  - `C2-E2E-4` [P2] (`src/risk_tier.rs`, `tests/risk_tier_and_gates.rs`): Aligned `critic_blocking_scope` keys with `Mem-Harness/crates/mh-core/src/contract.rs` (`enforce_full_sanitizer_matrix`, `enforce_adversarial_gate_redteam`, `enforce_zero_silent_p2`, `max_remediation_cycles`) and added full `RiskTier::R3` support (`RiskTier::parse`, `tier >= RiskTier::R2` oracle rules, and non-downgrading `apply_limes_signal`).
  - `C2-CB-7` [P2] (`src/mcp.rs`): Rejected non-primitive JSON-RPC `id` values (objects such as `{"obj":1}`, arrays, booleans) with `-32600 Invalid Request` and `"id": null` before dispatching any method.
- Added regression suite `tests/c2_regressions.rs` and wiki version log `wiki-local/versions/v0.29.0-c2-fixes.md`.

---

## 2026-12-25 -- 0.29.0 Velum v0.3.4 Core Subset Sync
- Synced embedded `src/velum/` subset (`compact.rs`, `crypto.rs`, `git_union.rs`, `health.rs`, `json.rs`, `json_parse.rs`, `root.rs`, `stamp.rs`; custom subset `mod.rs` preserved) verbatim from verified `Velum 0.3.4` (`compact.rs` recursive proportional compaction `C1-E2E-1`; `git_union.rs` case-insensitive `GIT_*` scrub + trusted OS `git` + `-c core.fsmonitor=false` `C1-RT-4`; `root.rs` OS system-root/drive-relative refusal & UTF-8 boundary fix `C1-RT-14`/`C1-CB-2`), updated `tests/velum_copy.rs` pinned hashes, refreshed `COMPLETE_PROJECT_DOCUMENTATION.md` and `wiki-local/`, and verified `velum embed-check src/velum` (`OK (release=0.3.4 kind=subset files=9 stamp=b72acc660bada776f78f6cf634999f74d88e926a05019071fde055b26900222a)`).

---

## 2026-12-25 -- 0.29.0 Combined Suite #1 Remediation (`C1-RT-7`, `C1-RT-4`)
- Fixed both Chisel-owned Combined Suite #1 P0 defects while leaving `src/velum/` untouched at `0.3.3`, keeping `Cargo.lock` at 1 pkg, and keeping all new/non-legacy modified `.rs` files `<500` exec LOC:
  - `C1-RT-7` [P0]: Hardened `src/engine/mod.rs` (`walk_code`, `parse_shard_spec`), `src/engine/analyze.rs` (`scan_code_files`), `src/git.rs` (`ls_code_candidates`, `untracked`), `src/fswatch.rs`, `src/engine/rust_tests.rs`, `src/engine/overlay.rs`, and `src/engine/query.rs` to reject symlinks and Windows NTFS directory junctions/reparse points (`os_trust::is_symlink_or_reparse` via `fs::symlink_metadata`) on every directory/file visited and enforce canonical containment inside canonical `project_root`.
  - `C1-RT-4` [P0]: Added `os_trust::trusted_git_executable` (fixed OS `git.exe` paths first, safe absolute non-CWD/non-temp `PATH` fallback strictly matching `git.exe` on Windows / `git` on Unix, never `.cmd`/`.bat`), case-insensitive `GIT_*` env scrubbing + `GIT_CONFIG_NOSYSTEM=1` + `GIT_CONFIG_GLOBAL=NUL`/`/dev/null` + `-c core.fsmonitor=false` in `git::safe_git_command` and `corpus_guard::collect_git_union_checked`, and migrated all Chisel git/denominator spawners (`runner_gate.rs`, `suppress/corpus.rs`, `cli.rs`, `cli_gates.rs`, `engine/overlay.rs`, `engine/query.rs`, `corpus_guard.rs`, `git.rs`).
- Added regression suite `tests/c1_regressions.rs` and wiki log `wiki-local/versions/v0.29.0-c1-fixes.md`.

---

## 2026-12-25 -- 0.29.0 Velum v0.3.3 Core Subset Sync
- Synced embedded `src/velum/` subset (`compact.rs`, `crypto.rs`, `git_union.rs`, `health.rs`, `json.rs`, `json_parse.rs`, `root.rs`, `stamp.rs`) verbatim from verified `Velum 0.3.3` (`git_union.rs` in-repo dir-junction ancestor + staged `120000` symlink guard; `root.rs` `pub fn is_windows_device_path` `VL-P2-2`), updated `tests/velum_copy.rs` pinned hashes, and verified `velum embed-check src/velum`.

---

## 2026-12-25 -- 0.29.0 Pass #2 Adversarial QA Remediation (`CH-P2-1`..`CH-P2-16`)
- Closed all 16 Pass #2 Adversarial QA defects (7 P0, 6 P1, 3 P2) while keeping `src/velum/` untouched (`velum embed-check src/velum` OK `0.3.2`), pure-`std` zero external dependencies (`Cargo.lock`=1 pkg), and `<500` exec LOC on all new and `<500`-tier modified modules:
  - `CH-P2-1` [P0]: Enforced ancestor + leaf `os_trust::is_symlink_or_reparse` BEFORE base canonicalization in `src/allowlist_sig.rs` (`resolve_contained_receipt_write`, `resolve_contained_read`, `reject_reparse_storage_dir`), `src/citation.rs` (`finalize_receipt` default + explicit paths), `src/store.rs` (`Store::open`), and `src/ready.rs`.
  - `CH-P2-2` [P0]: Hardened `src/runner_gate_rules.rs` to scan root `.cmd`/`.bat` runners, preserve whitespace word boundaries for `set`/`export`/`local`/`env`/`setx`/`?=` assignments, detect PowerShell `Set-Item Env:` / `[Environment]::SetEnvironmentVariable`, and flag Python/PowerShell/Node shadow-copy patch sinks.
  - `CH-P2-3` & `CH-P2-8` [P0/P1]: Added `src/corpus_guard.rs` and `git::strip_git_override_envs` (removing `GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`, `GIT_COMMON_DIR`, etc.) to block staged/corpus symlinks, Windows NTFS directory junctions on any ancestor, and git index mode `120000` entries across `runner-gate --staged|--corpus` and `suppress-scan --corpus`.
  - `CH-P2-4` [P0]: Extracted `src/syntax_lex.rs` from `src/syntax.rs`, fixing Rust escaped char literals (`'\''|'"'`), JS/TS regex literals (``/`/``), and C++14 digit separators (`1'000`, `0xFF'FF`).
  - `CH-P2-5` [P0]: Extended `src/suppress/rust.rs` and added `src/suppress/rust_macro.rs` for `r#` raw-ident attributes (`#[r#ignore]`, `#[r#allow]`, `#[r#cfg_attr]`), always-false `#[cfg(...)]` predicates (`any()`, `false`, `not(all())`) on tests and enclosing `mod`s, and `macro_rules!` `#[$meta]` attribute forwarding.
  - `CH-P2-6` [P0]: Tracked balanced `[...]`/`(...)` spans in `preceding_attr_start`, stopped blinding known code files on `\x00` in `suppress::scan_diff`, and required non-empty matching `git_tree` on per-test receipts in `src/citation_checks.rs`.
  - `CH-P2-7` [P0]: Validated/clamped wait & timeout durations (`waitSeconds`, `wait_ms`, `CHISEL_JOB_TIME_LIMIT_SECS`, `CHISEL_MCP_WAIT_SECS`) and switched to `saturating_add` + `Instant::checked_add`.
  - `CH-P2-9` & `CH-P2-10` [P1]: Blocked `sgconfig.yml` forbidden `testConfigs` segments at any path depth; stopped rationale scans at `*/`; banned `ALL`/`*` blanket rules; counted Unicode alphabetic chars while rejecting repeated-char filler (`why: aaa`); added flexible `#\s*shellcheck\s+disable`, `@ts-nocheck`, `.only`/`.fixme`, `# mypy: ignore-errors`, `# pylint: disable`, `# pyright: ignore`, `# nosec`, Go custom-receiver `.Skip` + `/*nolint*/`.
  - `CH-P2-11` [P1]: Added empty-extraction fail-closed, Allman + single-line enum support, and C/C++/Go leading-zero octal (`0755`) parsing in `src/bijection.rs` and `src/bijection_extract.rs`.
  - `CH-P2-12` [P1]: Migrated `note_job`, `cancel_job_value`, `start_job`, and `file_lock_tool` to atomic `Store::edit_and_save` so concurrent generation bumps never drop terminal `"cancelled"` state.
  - `CH-P2-13` [P1]: Rejected missing, non-numeric, and duplicate `Content-Length` headers as fatal framing errors in `src/mcp.rs::read_incoming`.
  - `CH-P2-14` [P2]: Decoded RFC 8259 UTF-16 surrogate pairs (`\ud83e\udd80`) in `src/json.rs`.
  - `CH-P2-15` [P2]: Rejected unknown flags (`-V`) and positionals on `chisel-mcp`/`serve-mcp` (exit `2`), validated job existence in `cancel_job_value` before writing cancel files, and enforced unsafe-path refusal on `capture`.
  - `CH-P2-16` [P2]: Added `src/sanitize.rs` redacting credentials (`ghp_`, `sk-`, `AKIA`, `Bearer `, PEM) and defanging prompt-injection tags (`</stored-data>`, `<system>`, `<instructions>`, `<untrusted_source>`) across MCP and gate outputs.
- Added full regression suites in `tests/pass2_qa_p0.rs`, `tests/pass2_qa_p0_b.rs`, `tests/pass2_qa_p1.rs`, and `tests/pass2_qa_p2.rs`.

---

## 2026-12-25 -- 0.29.0: Velum v0.3.0, Shared Standalone Conventions, Field Review P0 cold-start fix, Laws G1/G2/G4/G5/G6, Limes R2 hook
- Embedded `Velum v0.3.0` subset verbatim (`src/velum/{compact,crypto,git_union,health,json,json_parse,root,stamp}.rs`) and pinned hashes in `tests/velum_copy.rs` (`velum embed-check src/velum` PASS).
- Implemented 4 Shared Standalone Conventions + Field Review P0 cold-start fix:
  - Per-call `project_root` (`--project-root` / MCP `project_root`) defaulting to nearest git root and hard-refusing `$HOME`/filesystem roots unless `allow_home_root: true`.
  - Fast incremental `chisel warm` / `--warm` (`src/warm.rs`) + bounded synchronous `wait_ms` (default `5000`) on read MCP tools; genuine cold-start overruns return structured non-error `{"status":"indexing","health":"INDEXING","job_id":...,"progress":...}` (never MCP `isError: true`).
  - Compact-by-default MCP/CLI JSON output (`<= 4 KB`, opt-in `verbose: true`) and unambiguous 5-state `health` (`UNINDEXED | INDEXING | READY_EMPTY | READY | ERROR`) in `chisel ready --json`.
- Implemented Law G1 (`src/suppress/corpus.rs`, `src/runner_gate.rs`, `src/runner_gate_rules.rs`): whole-corpus raw UTF-8 pre-AST suppression scan (`suppress-scan --corpus` + ephemeral OS-temp `--self-test`, carving out strictly `sgconfig.yml` `testConfigs` YAML) and `runner-gate --staged|--corpus` blocking default-off offline audit gate toggles, CLI waiver backdoors, and Law G4 shadow-copy+patch build scripts while preserving genuinely slow optional lanes (fuzz / cloud E2E).
- Implemented Law G2 (`src/allowlist.rs`, `src/allowlist_sig.rs`): hardcoded `.sigillum/allowlist.json` (+ `.sig`, zero `--allowlist` CLI flag) enforcing strict JSON schema (rejecting unknown fields like `approvedBy`), `-n sigillum-allowlist` OpenSSH verification against `<os-home>/.config/sigillum/allowed_signers`, live `sha256-c1` `lineSha256`, and unused/stale entry fail-closed enforcement.
- Implemented Law G4 (`src/git.rs`, `velum::git_union`): NUL-safe tracked+untracked-minus-deleted denominator preserving `.h/.hh/.hpp/.hxx/.inl/.ipp` headers and `tests/**`/`gates/**`, emitting `denominator` + `subprocess_exit_code`.
- Implemented Law G5 (`src/citation.rs`, `src/citation_checks.rs`, `src/bijection.rs`, `src/bijection_extract.rs`): 3-link conjunctive `verify-citation` writing git-tree-stamped receipts for Adsertio `proof-cite:`, and cross-language 1-to-1 `bijection-diff`.
- Implemented Law G6 (`src/syntax.rs`, `src/syntax_tree.rs`, `src/presence.rs`): polyglot comment/docstring/string stripping (Rust nested `/* */` & `r#"..."#`, Python `"""..."""`, JS templates, Go raw strings, PowerShell `<# #>`) powering `check-presence` (`code-only` & `code-and-strings`, `comment_or_string_decoys_ignored`).
- Implemented Idea 2.2 Limes `R2` hook (`src/risk_tier.rs`): `tcb_added_in_diff > 0` or `--limes-receipt` with `summary.added_in_diff > 0` elevates `risk_tier` to `R2`.
- Exposed 5 new read-only MCP gate tools (`suppress_scan`, `runner_gate`, `verify_citation`, `bijection_diff`, `check_presence`) under the `gates` group (`34` total MCP tools across `7` groups, `27` read-only, `26` default Mem-Harness exposed); updated `README.md`, `tests/fixtures/mcp/default.jsonl`, `tests/surface_contract.rs`, `tests/tool_groups.rs`, `tests/round3.rs`, and added `tests/conventions_and_g1_g2.rs` + `tests/laws_g5_g6_and_limes.rs`.

---

## 2026-12-11 -- 0.27.0: the map follows HEAD; answers say how old the map is
- From the round-5 field report: the map sat about 160 commits behind HEAD for two days (`update` was manual), so the lead stopped using it.
- `src/engine/fresh.rs`: `read_head` (moved from `ready.rs`), `follow_head` (run by `Engine::dispatch` before a `FIRST_USE_TOOLS` call that is not routed to an overlay), `update_whole` (clears `directory`/`only_files` for the refresh), `age_text`. Replies gain `map_refreshed` or `map_age` (+ `auto_update_job_id` while an update job catches up).
- `update` reads `git log analyzed_head..HEAD` instead of `--since <newest date>` (which missed merged lanes' older commits: 143 of 160 on a Specula clone) and records `analyzed_head`.
- Overlays refresh with `update_whole` (the cached overlay engine kept the last call's `directory`) and add `map_age` if the overlay is not at the worktree's HEAD.
- `ready`: behind HEAD is `ready` with the count; an update job is `ready`.
- Tests: `tests/map_follows_head.rs`.

## 2026-11-29 -- 0.26.0: first use analyses, jobs report once, hints follow the switches, results become evidence and issues
- From a Mem-Harness field report on a large Rust workspace: the snapshot (moved by `CHISEL_STORAGE_DIR`) started empty and every tool answered as if there were no tests; `analyze` hinted at the switched-off `start_job`.
- `Engine::dispatch` runs `first_use` for `FIRST_USE_TOOLS`: a never-analysed project (no code units, no `analyzer_version`) is analysed first (CLI inline; MCP as a job waited up to 90 s, else `building` with the job). `mcp.rs` marks error and not-ready replies `isError`.
- Jobs: `run_bounded` waits until done by default (`waitSeconds` per call; `CHISEL_MCP_WAIT_SECS` caps); `job_status_value` always gives `status` + `summary`, `not_found` for an unknown id; `job_time_limit` (`CHISEL_JOB_TIME_LIMIT_SECS`). Progress stays in memory instead of a snapshot save per file.
- Hints: `job_status`/`cancel_job` in core; `mcp::visible_steps` drops hidden tools and prefixes names; `mcp::name_tools` prefixes underscore tool names in reply sentences; `tests/round3.rs` walks them with every optional group off.
- `src/ready.rs` and `counts.json` (written by `Store::edit_and_save`). `schemas::READ_ONLY` annotations.
- `record_result`: tree on every row, `evidence`, `worktree_root`; `note_issue` runs `capture` for the one result (an `Outcome.id` skips name resolution). Issues keep `last_tree`; a pass on it closes as `flaky`.
- `selection::results_on_tree` adds `tested_on_tree` / `not_run_on_tree` to `diff_impact`. `coupling` `branches`: files two or more live branches change.
- Specula analyse (847 code files, 3,681 test units, 36,385 edges): 25 s.

## 2026-11-26 -- 0.25.0 (untagged): passes record their tree; new cargo tests keep their analyze id

- From a cost experiment (walkdir, agents writing Adsertio claims at `chisel:.chisel/store#test:<id>`): every claim went stale after the commit that followed a dirty test run, and a test added since `analyze` was recorded as `tests:recursive:<name>`. Both cost an extra test run per task.
- `git::worktree_tree`: copy the index (keeps its stat cache), `git add -A -- :/ :(exclude).chisel` into the copy, `git write-tree`. Measured on a 5,000-file repository: 65 to 75 ms, clean or dirty; `read-tree HEAD` into an empty index rehashes every file and took 500 ms. `Engine::tested_tree` adds the storage folder to the excludes; `pass_entry` writes `tree` and `dirty` into `test_passes`.
- `engine/rust_tests.rs`: `derived_id` follows a cargo module path from the crate root to the file that defines the test, the way `build_tests_and_edges` will name it. `resolve_test` uses it when no test unit has that name.
- Cleared the clippy 1.97 warnings (`cargo clippy --all-targets -- -D warnings` is clean).

---

## 2026-11-15 -- release checksums, public wording

- Release workflow writes `SHA256SUMS` over the four binaries and uploads it with them. Existing releases are unchanged.
- Changelog measurements that named a private workspace now say "a large Rust workspace", with generic example paths. Version entries and the measured numbers stay.

## 2026-11-15 -- 0.24.0: diff_impact on real diffs

- Measured on a clone of a large Rust workspace (747 code files, 3,084 tests) before and after. Wide diff `ref=HEAD~6`: 778 rows, 236 at 1.0, first page one file, before; 889 ranked rows, 3 at 1.0, 33 distinct scores, after, with 22 changed tests and 45 guard tests above them. One-function diff (`toolkits::tags`): 1.0 direct row unchanged; the 0.5 call-graph row it had came through a closure misread as `fn call`, and is gone. One changed assertion: 8 tests through a helper before; that test first after.
- Ranking: `rank_by_breadth` in `engine/query.rs` sums, per test, edge weight times the rarity of each changed unit it reaches (`reach_log` from `impacted`).
- Hunks: `hunk_attribution` in `engine/issues.rs` maps each hunk to the innermost code unit or test unit.
- Calls: `call_sites_scoped` drops names the text binds; `RustResolver::narrow_free` resolves free calls by path, parent module and visibility, std modules to nothing.
- `engine/selection.rs`: always-run rules, `reads` detection (dropped when the scope is the root or spans two packages), guards folded per test file, narrow `run` commands (`--lib`, `--test <name>`), grouped summary. Review round: the one-function reply on that workspace went from 13,535 bytes (36 guard rows) to 1,723; the wide `HEAD~6` default reply is 27,536 bytes (0.23.0: 33,082).
- `auto_update`: a job past `auto_update_limit`; record_result message/platform/first failure; `stats` result lists.

---

## 2026-11-03 -- Cargo test discovery, docs, CI, version

- One test-file classifier. Rust files under `tests/` and `#[test]`-family functions are test units.
- Removed `library.md`, `file_health.md`, `file_health.json`, and `pending_updates.md`. They described the deleted Python package or were empty. `plan.md`, `ARCHITECTURE.md`, `CLAUDE.md`, and `COMPLETE_PROJECT_DOCUMENTATION.md` now describe the Rust tree.
- `chisel` and `chisel-mcp` no longer share `src/main.rs`. `collect_files` is compiled only for the kqueue path.
- CI runs `cargo test` on macOS and Windows as well as Linux.
- `--version` prints the package version. Removed `monitored_paths.txt` (it held one local absolute path).
- Cleared the clippy warnings reported by `cargo clippy --all-targets`.

---

## 2026-04-14 -- Review Thirteen fixes (kimi_review_2): risk_map crash, suggest_tests/diff_impact working_tree timeouts

### Summary

Addressed all confirmed bugs from Phase 13 WorkingTreeCoverageFuzzer findings:

- **Fix — `risk_map` crash with `working_tree=true`**: Root cause was `KeyError: 'heuristic'` in `impact.py:get_risk_map()` (and `compute_risk_score()`). Heuristic test edges created by `_backfill_heuristic_edges()` were not accounted for in the `edge_type_counts` dict. Added `"heuristic": 0` to both dicts so risk scoring no longer crashes when heuristic edges exist.
- **Fix — `suggest_tests` timeout on working-tree files**: Added `StaticImportIndex` instance caching to `ImpactAnalyzer` (`_get_static_index()`) so repeated calls reuse the already-built index. Added a fast-path in `engine.py:tool_suggest_tests()`: when `working_tree=True` and a file has no DB test edges, skip the expensive static index build and fall back directly to stem-matching.
- **Fix — `diff_impact` timeout under working-tree load**: Reused the cached `StaticImportIndex` via `self.impact._get_static_index()`. Changed `tool_diff_impact()` to only perform full static import scanning on **tracked** changed files; untracked files now rely on stem-matching fallback. This prevents timeouts when hundreds of untracked files are present.

### Files changed

- `chisel/impact.py` — Added `"heuristic"` to `edge_type_counts`; added `_get_static_index()` cache to `ImpactAnalyzer`; replaced inline `StaticImportIndex()` instantiations with cached accessor
- `chisel/engine.py` — `tool_suggest_tests()` working-tree fast-path; `tool_diff_impact()` static-scan limited to tracked files + cached index usage
- `CHANGELOG.md` — Documented the three fixes under [Unreleased]
- `findings/kimi_review_2/chisel.md` → `findings/kimi_review_2/chisel_closed.md` — Renamed to indicate closure

---

## 2026-04-10 -- Review Twelve fixes: single-author coupling, diff_impact working_tree, coverage granularity, risk reweighting

### Summary
Addressed all 4 confirmed gaps from RecipeLab Review Twelve (TestAffinityAnalyzer + RecipeComplianceEngine challenge):

- **Fix — Co-change coupling 0.0 for single-author**: Detected `distinct_authors == 1` in `_compute_churn_and_coupling()` and halved the adaptive threshold (`max(1, threshold // 2)`). Solo developers' commit patterns now surface coupling signal instead of universal 0.0. Author count stored in `meta.distinct_authors`.
- **Feature — `diff_impact` `working_tree` parameter**: Added `working_tree: bool` to `tool_diff_impact()` matching `suggest_tests` behavior. When enabled, builds a `StaticImportIndex` to perform full static import scanning for untracked files, finding tests that import new files by path (not just stem-matching). Updated schema, dispatch table, and CLI.
- **Fix — Binary coverage_gap**: Increased `_quantize_gap` from 4 steps (0.25 increments) to 20 steps (0.05 increments) for finer granularity. Expanded `proximity_adjustment` to apply to any file with `coverage_gap > 0.0` (not just completely untested files), giving partial credit to files imported by tested code.
- **Fix — risk_map uniform reweighting threshold**: Changed `apply_risk_reweighting()` to trigger on 2+ uniform components OR any zero-valued uniform component (provably absent data). Previously required 3+ uniform, which meant single-author projects with 2 zero-uniform components (coupling=0.0, test_instability=0.0) never got reweighted, diluting risk scores by ~40%.

### Files changed
- `chisel/engine.py` — Single-author detection + threshold halving, `tool_diff_impact` `working_tree` param with `StaticImportIndex`, new import
- `chisel/impact.py` — `_quantize_gap` steps 4→20, proximity adjustment for partial coverage
- `chisel/risk_meta.py` — Reweighting threshold lowered, zero-value uniform special case, uniform tracking as dict
- `chisel/schemas.py` — `diff_impact` schema: `working_tree` param + updated description, dispatch table
- `chisel/cli.py` — `--working-tree` flag for `diff-impact` subcommand
- `tests/test_cli.py` — Updated diff_impact mock assertion for new param
- `tests/test_engine.py` — Updated coverage_gap expected value (0.25→0.35)
- `tests/test_impact.py` — Updated coverage_gap expected value (0.75→0.65)
- `README.md` — Updated `diff_impact` tool description
- `CLAUDE.md` — Updated risk formula, co-change ingest, diff_impact, coverage gap, risk_meta docs
- `COMPLETE_PROJECT_DOCUMENTATION.md` — Updated engine.py and impact.py descriptions
- `findings/chisel.md` → `findings/chisel_closed.md` — Renamed to indicate closure

---

## 2026-04-10 -- Review Ten fixes: suggest_tests output cap, diff_impact stem-matching, coupling docs

### Summary
Addressed findings from RecipeLab Review Ten (TestPyramidAnalyzer challenge):

- **Bug fix — `suggest_tests` output explosion**: `working_tree=True` produced 600K+ characters of output in large projects (40+ new files). Added `_WORKING_TREE_SUGGEST_LIMIT = 30` constant in `engine.py` — results are now capped at 30 entries when `working_tree=True`, preventing unusable output. The `limit` parameter still overrides via dispatch-layer post-processing.
- **Enhancement — `diff_impact` stem-matching for untracked files**: Untracked files were detected by `diff_impact` but produced no test hits when they had no DB edges. Added stem-matching fallback: untracked files with no direct/co-change/import-graph hits now match tests by filename stem similarity (`source: "working_tree"`, score scaled by 0.4). Only matches with relevance >= 0.5 are included.
- **Documentation — coupling limitations**: Updated `schemas.py` coupling tool description and `CLAUDE.md` to explicitly state that co-change coupling requires multi-author commit history with many small commits, and solo projects should rely on `import_partners`.

### Files changed
- `chisel/engine.py` — `_WORKING_TREE_SUGGEST_LIMIT` constant, cap in `tool_suggest_tests`, stem-match fallback in `tool_diff_impact`
- `chisel/schemas.py` — Updated `coupling` and `diff_impact` tool descriptions
- `CLAUDE.md` — Updated `diff_impact`, `suggest_tests`, `coupling`, and working-tree mode docs

---

## 2026-03-27 -- v0.6.5: CUSTOM_EXTRACTORS + CHISEL_BOOTSTRAP

### Summary
- **`chisel/bootstrap.py`** + **`CHISEL_BOOTSTRAP`** env var so users load `register_extractor()` without forking CLI; tree-sitter remains user-installed.
- **`docs/CUSTOM_EXTRACTORS.md`**, **`examples/chisel_bootstrap_example.py`**, **`tests/test_bootstrap.py`**.
- Documentation parity across README, CONTRIBUTING, CLAUDE, ARCHITECTURE, wiki `spec-project`, AGENT_PLAYBOOK, ZERO_DEPS, COMPLETE_PROJECT_DOCUMENTATION.

---

## 2026-03-27 (later) -- Agent UX: background jobs, provenance, CI, zero-dep docs

### Summary
- **`start_job` / `job_status`**: stdlib-only background `analyze`/`update` via `threading` + `bg_jobs` SQLite table; CLI `start-job` / `job-status`.
- **Impact / `suggest_tests`**: `source` field (`direct` \| `co_change` \| `import_graph` \| `fallback` \| `working_tree`).
- **`risk_map` MCP**: `coverage_mode` wired in `_TOOL_DISPATCH`.
- **CI**: `scripts/check_version.py`, `scripts/benchmark_chisel.py`; **`docs/AGENT_PLAYBOOK.md`**, **`docs/ZERO_DEPS.md`**, **`examples/github-actions/chisel.yml`**.
- Ruff: removed dead `cycles` / `lang` assignments.

---

## 2026-03-27 -- Product re-orientation (agentic + multi-agent solo)

### Summary
Re-oriented README, CLAUDE.md, ARCHITECTURE.md, and COMPLETE_PROJECT_DOCUMENTATION.md toward **LLM agents** and **solo developers** running **multiple agent sessions** — emphasizing MCP-first usage, multi-process safety (locks, shared storage), and reframing git-derived “ownership” / “reviewer” tools as audit/heuristic signals rather than team workflows. Updated ecosystem and coupling copy to center import-graph and structured tool results.

### Follow-up
Aligned **`wiki-local/spec-project.md`** (tool specs, 22 tools, import-graph impact, `triage`, locks, `next_steps`, `git_error`) and **`CONTRIBUTING.md`** (agent/solo preamble, architecture table, MCP/tool wiring guidance) to the same positioning.

---

## v0.6.2 -- 2026-03-22 -- Scale Validation on Grafana (21k files)

### Summary
Stress tested Chisel against Grafana's 21,464-file monorepo. Found and fixed two bugs that only appear at scale: numstat parsing crash and unit-level churn subprocess explosion.

### Bugs Fixed
- **git_analyzer.py**: `_parse_log_output` — diff lines with tabs in `git log -L` output were being split into 3 tab-separated fields and misidentified as numstat entries, causing `ValueError: invalid literal for int() with base 10: '+'`. Fixed by validating that the first two fields are digits or `-` before `int()` conversion.
- **engine.py**: Unit-level churn via `git log -L` spawns one subprocess per function. With 62k code units, the analysis ran for 24+ minutes before being killed. Added `_UNIT_CHURN_FILE_LIMIT = 2000` — repos above this threshold skip per-function churn while still computing file-level churn for all files.

### Stress Test Results (Grafana)
- 14,334 code files scanned
- 62,379 code units extracted (Go + TypeScript + JavaScript)
- 3,870 test files discovered (Go test + Jest + Playwright)
- 22,155 test edges built
- Full analysis: ~3 minutes
- `risk_map` (14k files): 0.8 seconds (batch queries)
- `test_gaps` (48k results): 0.2 seconds

### Tests
- 553 tests, all passing

---

## v0.6.1 -- 2026-03-22 -- Multi-Line Block Comments, Python 3.11+, Test Coverage Gaps

### Summary
Three targeted fixes: multi-line `/* */` block comment tracking across lines (correctness bug), minimum Python bumped to 3.11 with Z-suffix workaround removed, and test coverage gaps filled for `_limit`, `tool_record_result`, `tool_stats`, and MCP `limit` parameter.

### Block Comment Fix (ast_utils.py)
- `_strip_strings_and_comments` now accepts and returns `in_block_comment: bool` state
- `_find_block_end` propagates block comment state across lines
- Previously, braces inside multi-line `/* ... */` comments were counted, potentially returning wrong block-end positions for C/C++/Java/Go/Rust/etc.
- 6 new tests verify enter/exit/spanning behavior

### Python 3.11+ (metrics.py, pyproject.toml, ci.yml)
- Minimum Python bumped from 3.9 to 3.11 (Python 3.9 EOL October 2025, 3.10 EOL October 2026)
- Removed dead `Z`-suffix workaround in `_parse_iso_date` — `fromisoformat` handles `Z` natively since 3.11
- CI matrix updated: 3.9-3.13 → 3.11-3.14
- Removed 3.9/3.10 classifiers

### Test Coverage Gaps Filled
- `test_engine.py`: `test_tool_record_result` and `test_tool_stats` at integration level
- `test_cli.py`: `TestLimitParameter` class — `_limit()` helper, CLI truncation, non-list passthrough
- `test_mcp_server.py`: `test_call_with_limit` — MCP server limit pass-through
- 553 tests total, all passing

---

## v0.6.0 -- 2026-03-22 -- Pluggable Extractors, Batch Queries, Cross-Platform Locks

### Summary
Four architectural improvements: pluggable AST extraction for tree-sitter/LSP integration, batch SQL to eliminate N+1 in risk_map, process-level shared locks for concurrent reads, cross-platform ProcessLock (Windows support via LockFileEx).

### Pluggable AST Extraction (ast_utils.py)
- `register_extractor(language, fn)` stores custom extractors in `_custom_extractors` dict
- `extract_code_units()` checks custom extractors first, falls back to built-in regex
- `unregister_extractor(language)` reverts to built-in (raises KeyError if not registered)
- `get_registered_extractors()` returns shallow copy for introspection
- Zero new dependencies — registry is just callable hooks

### Batch SQL Queries (storage.py, impact.py)
- 5 new batch methods: `get_edges_for_code_batch`, `get_code_units_by_files_batch`, `get_co_changes_batch`, `get_churn_stats_batch`, `get_blame_batch`
- `_chunked()` helper splits lists into chunks of 900 to stay under SQLite's 999-variable limit
- `impact.get_risk_map()` rewritten to use batch queries — ~5 total queries instead of N*5
- `compute_risk_score()` unchanged for single-file use

### Process-Level Read Locks (engine.py)
- All 12 read tool methods now acquire `_process_lock.shared()` (outer) + `lock.read_lock()` (inner)
- `tool_record_result` now acquires `_process_lock.exclusive()` + `lock.write_lock()`
- `analyze()` and `update()` already used exclusive locks — no change
- Lock nesting order: process lock (outer) → RWLock (inner) — always consistent

### Cross-Platform ProcessLock (project.py)
- Module-level `_IS_WINDOWS = sys.platform == "win32"` for platform detection
- Unix: `fcntl.flock` (unchanged behavior)
- Windows: `ctypes` calls to `kernel32.LockFileEx`/`UnlockFileEx` — supports both shared and exclusive locks
- `_flock(fd, exclusive)` and `_funlock(fd)` are platform-neutral module functions
- `ProcessLock._acquire(exclusive: bool)` replaces platform-specific lock type constants

### Tests
- 18 new tests: extractor registry (6), batch queries (7), cross-platform lock (3), engine lock wiring (2)
- 540 tests total, all passing

---

## v0.5.4 -- 2026-03-22 -- Codebase Audit: Simplify, Modernize, Harden

### Summary
Full codebase audit across all 12 source files using 7 parallel exploration agents. Fixed latent bugs, simplified code patterns, modernized Python syntax, consolidated dispatch logic, corrected stale documentation.

### Bugs Fixed
- **engine.py**: `_parse_and_store_code_units()` read files with `Path.read_text()` without error handling — if a file vanished between scan and parse, the entire analysis crashed with an unhandled `OSError`. Now gracefully skips the file.
- **schemas.py**: The `_LIMIT_PROP` dict was shared by reference across all 11 tool schemas — any mutation would silently corrupt all schemas. Now each schema gets its own copy via `dict()`.
- **cli.py**: `record-result` without `--passed` or `--failed` silently defaulted to "passed", making the `--passed` flag useless. The mutually exclusive group is now `required=True`.
- **glossary.md**: Co-change coupling risk weight listed as 0.3 (old 4-component formula) instead of current 0.25.
- **glossary.md**: Tool dispatch table reference pointed to `mcp_server.py` instead of `schemas.py` (moved in v0.4.0).

### Code Simplified
- **engine.py**: `_detect_diff_base()` for-loop + early return replaced with `next()` generator expression
- **engine.py**: Removed `pathlib.Path` import — single `Path.read_text()` replaced with `open()` + try/except
- **ast_utils.py**: Removed `getattr(node, "end_lineno", None)` guards (unnecessary since Python 3.9+ guarantees `end_lineno`)
- **ast_utils.py**: Removed redundant `lang is None` check in `extract_code_units()` (`None` is never a key in `_EXTRACTORS`)
- **storage.py**: `_normalize_unit_name` simplified from `if is not None` to `or ""`
- **impact.py**: Loop-building-a-set in `get_risk_map()` replaced with set comprehension

### Code Modernized
- **git_analyzer.py**: Walrus operator in `get_changed_files()` eliminates double `.strip()` per line
- **test_mapper.py**: `extract_test_dependencies()` converted from instance method to `@staticmethod` with `_DEP_EXTRACTORS` dispatch dict (replaces 11-branch if/if chain)
- **test_mapper.py**: Uses `normalize_path()` from `project.py` instead of `os.path.relpath()` for cross-platform path consistency

### Documentation
- Updated all docs to reflect changes: COMPLETE_PROJECT_DOCUMENTATION.md, CLAUDE.md, CHANGELOG.md, glossary.md, spec-project.md
- Fixed stale co-change weight, tool dispatch location, dep graph, CLI subcommand count
- Added Python 3.14 classifier to pyproject.toml

### Tests
- All 522 tests pass, no regressions

---

## v0.5.0 -- 2026-03-22 -- Improved Edge Quality, AST Robustness, PyPI Publishing

### Summary
Addressed three structural gaps identified in codebase assessment: (1) fragile regex AST extraction for newer languages, (2) name-only test edge matching creating false positives, (3) missing PyPI publish automation. Added proximity-based edge weighting, Python import-path matching, improved regex patterns for 8 languages, and comprehensive test coverage for all of them.

### Edge Quality Improvements
- **Proximity weighting**: `_compute_proximity_weight()` in `test_mapper.py` scores test-to-code edges based on directory distance (1.0 same dir → 0.4 distant). Stored in the existing `weight` column on `test_edges`.
- **Python import-path matching**: `_matches_import_path()` resolves `from myapp.utils import foo` to `myapp/utils.py:foo` specifically, preventing false edges to unrelated `foo` functions in other modules. Falls back to name-based matching for calls and non-Python languages.
- **Impact on existing behavior**: All edge weights are ≤ 1.0 (same as before for same-directory matches). `impact.py` already uses the `weight` field, so impact analysis automatically benefits from higher-precision edges.

### AST Regex Improvements
- **Nested generics** (C#, Java, C++): `(?:<[^>]*>)` → `(?:<(?:[^<>]|<[^>]*>)*>)` — handles `Dictionary<string, List<int>>`, `Map<String, List<Integer>>`
- **Annotations/attributes** (C#, Java, Swift): Added prefix patterns `^(?:\s*@\w+...)*` and `^(?:\s*\[[^\]]*\]...)*` to handle `@Override`, `@Entity`, `[Test]`, `[Serializable]`, `@objc`
- **Kotlin extension functions**: `fun\s+(?:[A-Za-z_]\w*\.)?(?P<name>...)` — `fun String.toSnake()` now extracts `toSnake` (was extracting `String`)
- **C++ template functions + destructors**: Added `template<...>` prefix, `~?` in name capture for destructors
- **Dart factory/getters/setters**: Regex accepts `factory` keyword and `get`/`set` keyword before function names

### PyPI Publishing
- Added `.github/workflows/publish.yml` — triggers on tag push (`v*`), builds with `python -m build`, publishes via OIDC trusted publishing (`pypa/gh-action-pypi-publish`)

### Documentation
- **spec-project.md**: Complete rewrite — all 15 tools specified (was missing diff_impact, update, test_gaps, record_result, stats), all 12 languages in table with AST method details, all 17 CLI subcommands listed, new "Test Edge Weighting" section
- Updated CLAUDE.md with edge weighting and AST improvement notes

### Tests
- 63 new tests for 8 newer languages (C#: 9, Java: 8, Kotlin: 8, C++: 8, Swift: 7, PHP: 6, Ruby: 8, Dart: 9)
- 9 new tests for proximity weighting and import-path matching
- 522 tests total, all passing

---

## v0.4.1 -- 2026-03-22 -- Codebase Audit: Simplify, Modernize, Fix

### Summary
Full codebase audit across all 12 source files using 6 parallel exploration agents. Removed dead code, consolidated duplicated logic, modernized syntax, fixed documentation drift, and added missing error logging.

### Dead Code Removed
- **project.py**: `self._fd = None` on `ProcessLock` — never read or assigned after init

### Code Consolidated
- **project.py**: `exclusive()` and `shared()` were near-identical 10-line methods differing only in lock type; consolidated into shared `_acquire(lock_type)` helper
- **test_mapper.py**: `parse_test_file()` duplicated the exact logic from `_check_rust_test()` and `_check_cpp_test()` inline; extracted `_check_rust_test_content()` and `_check_cpp_test_content()` content-only helpers shared by both paths

### Bugs Fixed
- **storage.py**: `timeout=30` on `sqlite3.connect()` was redundant — `PRAGMA busy_timeout=30000` (set on the next line) overrides it. Removed the dead parameter
- **storage.py**: Restructured `get_direct_impacted_tests()` condition — the old `len(changed_functions) > 0` followed by a separate `changed_functions is not None` check was logically redundant
- **mcp_server.py**: Negative `Content-Length` values were not rejected (only zero was checked)
- **mcp_stdio.py**: `call_tool()` caught exceptions but never logged them server-side, making debugging impossible
- **metrics.py**: Docstring claimed "no file path filtering needed" for unit-level churn, but the code does filter

### Modernization
- **project.py**: `str.removeprefix("./")` replaces manual `if startswith / slice` pattern (Python 3.9+)
- **git_analyzer.py**: Walrus operator (`:=`) for regex match-then-check in `_parse_blame_output()` and `_parse_diff_functions()`
- **engine.py**: `functions if functions else None` → `functions or None`
- **test_mapper.py**: `lang == "java" or lang == "kotlin"` → `lang in ("java", "kotlin")`

### Performance
- **impact.py**: `suggest_reviewers()` parsed the same ISO dates 2-3 times per commit; now caches parsed datetimes per author

### Documentation
- Updated risk formula in `spec-project.md` (was still showing old 4-component 0.4/0.3/0.2/0.1 weights instead of current 5-component 0.35/0.25/0.2/0.1/0.1)
- Updated tool count from "10" to "15" in spec-project.md
- Updated README language/framework lists to include all 12 supported languages
- Updated version across `__init__.py`, `pyproject.toml`, `COMPLETE_PROJECT_DOCUMENTATION.md`, `CHANGELOG.md`

### Tests
- All 450 tests pass, no regressions

---

## v0.3.3 -- 2026-03-17 -- Codebase Audit & Cleanup

### Summary
Full codebase audit across all 10 source files and 11 test files. Fixed bugs, removed dead code, eliminated redundancy, and improved encapsulation.

### Bug Fixes
- **engine.py**: `_scan_code_files()` was case-sensitive for extensions (`.PY` files skipped); now uses `.lower()`
- **engine.py**: `_scan_code_files()` called inside `write_lock()` in `update()`, blocking readers during filesystem walk; moved outside lock
- **git_analyzer.py**: `compute_churn()` `commit_count` included commits with unparseable dates that were skipped in analysis; now counts only analyzed commits
- **git_analyzer.py**: `_parse_diff_functions()` fell back to raw hunk context as function name (producing garbage like `class Foo:`); now skips non-function contexts
- **cli.py**: `--passed`/`--failed` flags on `record-result` were not mutually exclusive; both given silently ignored `--failed`; now uses `add_mutually_exclusive_group()`
- **cli.py**: `cmd_serve` did not clean up engine on non-KeyboardInterrupt exceptions; now uses try/finally

### Dead Code Removed
- **storage.py**: Removed `get_latest_commit_date()` — never called from any production code

### Code Improvements
- **engine.py**: `_detect_diff_base()` no longer calls private `GitAnalyzer._run_git()`; new public `get_current_branch()` and `branch_exists()` methods added to `GitAnalyzer`
- **cli.py**: Added `--no-exclude-tests` flag to `test-gaps` subcommand (was present in MCP schema but missing from CLI)
- **cli.py**: Removed duplicate `shared` parent from top-level parser (subcommands already inherit it)
- **storage.py**: Fixed `get_stats()` docstring (`blame_blocks` → `blame_cache`)
- **storage.py**: Added `ORDER BY` to `get_all_test_units()` for deterministic results
- **storage.py**: `cleanup_orphaned_test_results()` now passes tuple instead of list to `_execute()` for consistency
- **test_mapper.py**: Eliminated triple file read for Rust test files (content now read once, reused for framework detection)
- **mcp_stdio.py**: `_run_server()` now reuses `create_server()` instead of duplicating engine creation logic
- **cli.py**: Removed extra blank line between `_limit()` and command handlers

### Tests
- Updated 4 test assertions to match code changes (removed 2 dead-code tests, updated 2 CLI mock assertions)
- All 404 tests pass, ruff lint clean

---

## v0.1.0 -- 2026-03-16 -- Initial Implementation

### Summary

Built the complete Chisel system from scratch: a zero-dependency test impact analysis and code intelligence tool for LLM agents.

### What was built

- **SQLite persistence layer** (`storage.py`): WAL-mode database with 9 tables (`code_units`, `test_units`, `test_edges`, `commits`, `commit_files`, `blame_cache`, `co_changes`, `churn_stats`, `file_hashes`). All CRUD operations with upsert semantics. Foreign key enforcement intentionally disabled to support stale test detection via orphaned edge references.
- **Multi-language AST extraction** (`ast_utils.py`): Python extraction using the `ast` module with regex fallback for syntax errors. JavaScript/TypeScript, Go, and Rust extraction via regex patterns. `CodeUnit` dataclass for representing functions, classes, structs, enums, and impl blocks. Shared `_SKIP_DIRS` constant for directory filtering.
- **Git analysis** (`git_analyzer.py`): Parsing of `git log --numstat` and `git blame --porcelain` output via subprocess (no gitpython dependency). Churn score computation using the formula `sum(1 / (1 + days_since_commit))`. Ownership computation from blame blocks. Co-change coupling detection across file pairs (threshold: >= 3 co-commits).
- **Test mapper** (`test_mapper.py`): Automatic test file discovery with framework detection for pytest, Jest, Go test, Rust `#[test]`, and Playwright. Dependency extraction (imports and function calls) per language. Test-to-code edge building by matching extracted dependencies against known code units.
- **Impact analysis** (`impact.py`): Finding impacted tests for changed files via direct test edges and transitive co-change coupling. Risk scoring with formula: `0.4*churn + 0.3*coupling_breadth + 0.2*(1-test_coverage) + 0.1*author_concentration`. Stale test detection (tests referencing removed code units). Reviewer suggestions based on commit activity.
- **Engine** (`engine.py`): Orchestrator class tying together Storage, GitAnalyzer, TestMapper, ImpactAnalyzer, and RWLock. Full `analyze()` pipeline: scan code files, extract code units, discover tests, parse git history, compute churn and co-changes, run blame, build test edges. Incremental `update()` method using file content hashes. 10 `tool_*()` methods, one per MCP tool.
- **CLI** (`cli.py`): argparse-based CLI with 12 subcommands (`analyze`, `impact`, `suggest-tests`, `churn`, `ownership`, `coupling`, `risk-map`, `stale-tests`, `history`, `who-reviews`, `serve`, `serve-mcp`). JSON output mode via `--json` flag.
- **HTTP MCP server** (`mcp_server.py`): ThreadedHTTPServer with `GET /tools`, `GET /health`, `POST /call` endpoints. JSON Schema definitions for all 10 tools. Tool dispatch table mapping tool names to engine methods.
- **stdio MCP server** (`mcp_stdio.py`): Async MCP-compliant server using the optional `mcp` Python package. Communicates over stdin/stdout for Claude Desktop and Cursor integration.
- **Read-write lock** (`rwlock.py`): Multiple concurrent readers or one exclusive writer, used by the engine for thread-safe storage access.
- **Test suite**: 305 tests covering all modules.

### Design decisions established

- Zero external dependencies (stdlib only).
- Git as the sole source of truth (subprocess, not gitpython).
- Incremental analysis via file content hashing.
- Blame caching keyed by file content hash.

---

## v0.2.0 -- 2026-03-16 -- MIT License, Unit-Level Churn

### Summary

Added MIT license and extended churn analysis to the function level.

### What changed

- **MIT license**: Added `LICENSE` file to the project root.
- **Function-level git log** (`git_analyzer.py`): New `get_function_log()` method using `git log -L :funcname:file` to retrieve commits that touched a specific function.
- **Unit-level churn** (`engine.py`): `analyze()` now computes churn stats per function (not just per file). For each code unit of type `function` or `async_function`, the engine calls `get_function_log()` and stores the resulting churn stats with the unit name. The `compute_churn()` method was updated to accept a `unit_name` parameter: when provided, all commits are assumed pre-filtered by `git log -L` and used directly without file-path filtering.

---

## v0.3.0 -- 2026-03-16 -- Codebase Cleanup, Storage Refactor, Ownership/Reviewers Differentiation

### Summary

Major cleanup pass: refactored storage to use a single persistent connection, differentiated ownership from reviewer suggestions, removed dead code, and fixed multiple bugs.

### What changed

- **Storage refactor** (`storage.py`): Replaced per-method connection creation with a single persistent SQLite connection (`check_same_thread=False`). WAL mode and PRAGMA settings applied once at init. Added `close()` method for proper lifecycle management. `_connect()` now returns the persistent connection rather than creating a new one.
- **Ownership vs. reviewers differentiation** (`impact.py`):
  - `get_ownership()` returns blame-based authorship with `role: "original_author"` -- shows who wrote the code.
  - `suggest_reviewers()` returns commit-activity-based suggestions with `role: "suggested_reviewer"` -- shows who has been actively maintaining the file and is best positioned to review.
  - MCP tool descriptions in `mcp_server.py` updated to clarify the distinction.
- **Shared constants** (`ast_utils.py`): Moved `_SKIP_DIRS` to `ast_utils.py` as the canonical location. Both `engine.py` and `test_mapper.py` now import it from there instead of defining their own copies.
- **Scoped analysis** (`engine.py`): `tool_analyze()` / `analyze()` now accepts a `directory` parameter to scope code scanning to a subdirectory while keeping git log and test discovery project-wide.
- **Helper extraction** (`impact.py`): New `_aggregate_blame_lines()` helper to deduplicate blame aggregation logic used by both `get_ownership()` and `_author_concentration()`.
- **Import consolidation** (`mcp_stdio.py`): `_TOOL_DISPATCH` and `_TOOL_SCHEMAS` now imported from `mcp_server.py` instead of being duplicated.
- **Module-level compilation**: Blame header regex in `git_analyzer.py` compiled once at module level. `defaultdict` imports in `impact.py` moved to module level.

### Bugs fixed

- Redundant `compute_file_hash` call per code unit during analysis (was called once per unit instead of once per file).
- First-write-wins logic in `get_impacted_tests()` was dropping higher-score test edges; changed to keep the highest score.
- `_strip_strings_and_comments()` incorrectly treated `#` as a comment for JS/TS/Go/Rust (only valid for Python, which uses `_py_block_end` instead).
- `cli.main()` discarded handler return values.
- Go import parsing failed on aliased imports.

### Dead code removed

- Unreachable loop in `engine.py` (lines 98-102).
- Unused `_print_table` function in `cli.py`.
- Unused imports across test files.
- Dead `framework` parameter in `extract_test_dependencies`.

### Test suite

- 3 new tests added (313 total).

---

## v0.3.2 -- 2026-03-17 -- Deep Code Review Round 3: Semantic Bugs, Dead Code, Refactoring

### Summary

Third comprehensive code review using 10 parallel agents to audit every module, cross-validate inter-module contracts, and identify semantic bugs. Fixed 7 bugs (including 2 logic errors that silently produced wrong results), consolidated duplicate code, and hardened error handling.

### Bugs fixed

- **`impact.py`**: `changed_functions or None` converted an empty list `[]` to `None`, causing `get_impacted_tests()` to return ALL tests when the caller explicitly said "no functions changed" (should return none). Root cause: Python's `[] or None` evaluates to `None` because empty list is falsy.
- **`impact.py`**: `get_risk_map(directory="src")` used bare `startswith("src")` which incorrectly matched paths like `src_backup/file.py`. Changed to `startswith("src/")` with proper path boundary.
- **`cli.py`**: `cmd_stale_tests` displayed a nonexistent `"reason"` field (always blank). The actual field from `detect_stale_tests()` is `"edge_type"`. This was masked by the old defensive `.get("reason", "")` fallback.
- **`mcp_server.py`**: `ChiselMCPServer.stop()` closed the engine but didn't set `self._engine = None`, leaving a stale reference. Inconsistent with `_httpd` and `_thread` cleanup.
- **`mcp_stdio.py`**: `create_server()` created a `ChiselEngine` captured in a closure with no cleanup path. Engine now stored as `server._engine` for caller cleanup.
- **`git_analyzer.py`**: `compute_churn()` called `_parse_iso_date()` without try-except, so a malformed commit date would crash the entire churn computation. `compute_co_changes()` already had the guard — now both are consistent.
- **`tests/test_cli.py`**: 6 test mocks had incorrect field names (`score` vs `relevance`, `reason` vs `edge_type`, missing `percentage`/`recent_commits`/`date`/`author`/`message`). These never failed because the old CLI code used defensive fallback chains that silently returned defaults.

### Code consolidated

- **`ast_utils.py`**: Replaced 3 near-identical functions (`_extract_js_ts`, `_extract_go`, `_extract_rust`) with a shared `_extract_brace_lang(file_path, content, patterns)` helper. Each language now defines a pattern table (`_JS_TS_PATTERNS`, `_GO_PATTERNS`, `_RS_PATTERNS`) — a list of `(regex, unit_type)` tuples where `unit_type` can be a string or a `callable(match) -> (name, type)` for dynamic extraction (Go's `kind` group, Rust's `impl` name stripping). Net reduction: ~50 lines.
- **`storage.py`**: Deduplicated the identical 6-line SELECT/JOIN clause in `get_direct_impacted_tests()` into a local `base_sql` variable shared by both query paths.

### Dead code removed

- **`cli.py`**: Removed `_print_result()` function (only used once by `cmd_churn`, dict branch was unreachable). Inlined the list iteration.
- **`cli.py`**: Stripped all `.get("x", .get("y", ...))` defensive fallback chains across 10 command handlers. The engine returns well-defined dicts — the fallbacks masked field name mismatches (proven by the test mock fixes above).

### Test fixes

- Updated 6 CLI test mocks to use correct field names matching actual engine output contracts.
- Updated `test_risk_map_with_directory` to use directory-style paths (`src/app.py`) instead of exploiting the old buggy prefix behavior.
- Fixed misleading comment on `_py_block_end` return value.
- 334 tests (count unchanged).

---

## v0.3.1 -- 2026-03-17 -- Comprehensive Code Review and Bug Fixes

### Summary

Full codebase audit using parallel agents to review every module, cross-validate all inter-module dependencies, and verify test coverage. Fixed 5 bugs, removed 5 instances of dead code, and made 4 performance/quality improvements.

### Bugs fixed

- **`git_analyzer.py`**: `_parse_diff_functions()` returned full declaration lines (e.g. `def foo():`) instead of bare function names (`foo`). This caused the `changed_functions` filter in `impact.py:get_impacted_tests()` to silently match nothing, making function-level impact filtering a no-op.
- **`cli.py`**: `cmd_suggest_tests` read `item.get("score")` but `ImpactAnalyzer.suggest_tests()` returns key `"relevance"`. Score always displayed as empty string in human output.
- **`engine.py`**: `tool_churn` fell back to returning all file churn stats even when a specific `unit_name` was requested and not found. Now returns `[]` for missing units.
- **`cli.py`**: All 10 `cmd_*` handlers created `ChiselEngine` instances without closing them, leaking SQLite connections. Changed to `with ChiselEngine(...) as engine:`.
- **`mcp_server.py`**: `ChiselMCPServer.stop()` didn't call `engine.close()`, leaking the SQLite connection.

### Dead code removed

- `Storage.delete_test_units_by_file()` and `Storage.delete_edges_for_test()` -- defined but never called from any module.
- Unreachable `framework == "rust"` branch in `TestMapper.detect_framework()` -- no pattern in `_FRAMEWORK_PATTERNS` produces `"rust"`.
- Unreachable `handler is None` guard in `cli.main()` -- argparse validates subcommands.
- Unused `_project_dir` and `_storage_dir` fields on `ChiselMCPServer`.

### Performance and quality improvements

- `engine.update()` called `parse_log()` twice (once partial, once full) -- now calls it once.
- `test_mapper.build_test_edges()` re-read the same file for every test unit from that file -- added file content cache.
- `impact.py` moved lazy `GitAnalyzer` import to module top-level (no circular import risk).
- `ast_utils.extract_code_units()` added `None` guard for extractor lookup defensively.

### Test fixes

- Engine fixture in `test_engine.py` changed from `return` to `yield` + `close()` to avoid connection leaks.
- Simplified overly complex `test_cmd_serve_human` (removed dead `_orig` import, unnecessary `sys.modules` manipulation).
- Added `_make_engine_mock()` helper for CLI handler tests to support context manager protocol.
- Updated assertions in `test_git_analyzer.py` and removed tests for deleted `Storage` methods.

### Test suite

- 334 tests (removed 2 tests for deleted methods, adjusted 3 assertions).

## 2026-06-11 — v0.12.0 modernization pass (Claude Code + wikifier)

Full-codebase survey via five parallel review agents, with wikifier activated on
this repo (exclude_patterns.txt added; library.md + health matrix now live).

### Interface parity

- `cancel_job` gained a `_TOOL_SCHEMAS` entry — it was dispatch-only, so MCP
  clients never saw it in tool listings. Parity test added.
- `shard` exposed end-to-end (MCP schemas/dispatch + CLI `--shard` for
  analyze/update/start-job); `start_job` validates unknown shards.

### Bug fixes

- `_with_shard()` swapped shared engine attributes — cross-thread shard leak
  under the threaded HTTP server. Now thread-local properties.
- Unknown-shard error paths raised `TypeError` (`sorted()` over `None` + str keys).
- Swift Testing `@Test` regex was unreachable (`swift_test` vs `xctest` naming);
  Java/Kotlin parameterized annotations and C# stacked attributes hid tests.
- `test_gaps` static-import filter could erase all gaps (barrel/re-export false
  "all covered"); WIP working-tree diff cleaned up, kept, and tested.
- Constant ternary in `_working_tree_suggest` (source always "working_tree").
- `:memory:`/`file:` URIs rejected as storage dirs (stray `:memory:/` dir removed).
- `_quantize_gap` clamped to 1.0; 5 ruff E741s; stale CLI test expectation.

### Removed

- Dead `Storage._ensure_main_conn()`, `ImpactAnalyzer._import_graph_undirected_neighbors()`,
  duplicated conditional in `_suggest_tests_impl`.

### Docs

- README de-smart-quoted (MCP JSON example now valid); cancel_job/optimize_storage
  rows added. CHANGELOG reordered (0.9.0 was above Unreleased), missing 0.10.0
  entry reconstructed, 0.12.0 entry added. COMPLETE_PROJECT_DOCUMENTATION.md
  refreshed (was v0.9.0, missing 5 modules + 8 test files).

Result: 810 tests passing (794 + 17 new − 1 pre-existing failure fixed), ruff clean.

## 2026-06-11 — v0.13.0 performance pass (Claude Code + wikifier)

Resolved the logged directory-scoped-analyze issue by fixing the actual root
causes rather than scoping test discovery (tests legitimately live outside
the scoped dir):

- **gitignore-aware scanning**: `git_visible_paths()` in project.py; both
  walks filter through `git ls-files --cached --others --exclude-standard`
  and prune ignored trees. Opt-out: `CHISEL_INCLUDE_IGNORED=1`. Non-git →
  unfiltered. Test files found on this repo: 3,895 → 26.
- **build_test_edges memoization**: per-module-path match caching +
  per-file dep extraction. 33M `_matches_import_path` calls → thousands.
  A/B-verified byte-identical edges (14,667), 17.6s → 0.23s (76×).
- **update() gating**: edge rebuild skipped when no changes
  (`edge_rebuild_skipped: true`); per-function `git log -L` churn limited
  to changed files. No-op update ~18s → 0.14s; full analyze 19.4s → 2.3s.
- **CLI exit codes** (discovered while dogfooding): `sys.exit(main())`
  exited 1 on every successful command and dumped the result dict to
  stderr. New `cli_entry` console entry point converts results to codes.

826 tests passing (15 new), ruff clean. Profiled with cProfile; verified
with stash-based A/B at function level.


## 2026-12-25 — v0.29.0 Meta-Review #2 MCP framing hardening (`MR2-S-9`, `MR2-L-11`)

- Extracted `src/mcp_frame.rs` (`MAX_BODY_BYTES = 4 MiB`, `MAX_SKIP_BODY_BYTES = 16 MiB`, `OVERSIZED_ID_PREFIX_BYTES = 8 KiB`, iterative zero-panic `extract_oversized_id`).
- Updated `src/mcp.rs` to return `-32600` with extracted primitive `"id"` and matching framing (`Content-Length` vs newline), keeping sessions alive for `<= 16 MiB` drained frames and failing fatally immediately above `16 MiB` to prevent DoS hangs.
- Added `tests/mr2_regressions.rs` and updated `COMPLETE_PROJECT_DOCUMENTATION.md` + `wiki-local/versions/v0.29.0-mr2-fixes.md`.
