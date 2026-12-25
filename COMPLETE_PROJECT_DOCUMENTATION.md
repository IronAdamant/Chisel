# Chisel

Updated: 2026-12-26 (v0.29.0 — Velum v0.3.6, Meta-Review #2 fixes `MR2-S-9`/`MR2-L-11`, Combined Suite #2 fixes `C2-E2E-1`/`C2-E2E-4`/`C2-CB-7`, 4 Shared Standalone Conventions, Field Review P0 cold-start fix, Laws G1/G2/G4/G5/G6, Limes R2 hook).

Purpose: inventory of this repository. The program you run is the Rust binary from `src/`. Read `AGENTS.md` for calls and `ARCHITECTURE.md` for how the pieces fit.

Storage is the snapshot `.chisel/store`. Chisel does not open `chisel.db`. `:memory:` and `file:` paths are rejected. Do not pip-install Chisel and do not use SQLite as the store.

Status values: `no_data`, `no_changes`, `no_edges`, `git_error`, `stale_db`, `error`, `unsupported`, `auto_queued`.

`no_data` and `stale_db` exit 0. `error` and `git_error` exit 1.

`library.md`, `file_health.md`, and `file_health.json` were removed. They were generated maps of the deleted Python package. Nothing in this tree regenerates them. `monitored_paths.txt` was removed because it held one machine's absolute path and the binary does not read it.

## Root

| Path | Purpose |
|---|---|
| `README.md` | How to build and call the binary. |
| `AGENTS.md` | Agent contract: status values, flags, scale limits. |
| `CLAUDE.md` | Short orientation for agents that load this file first. |
| `ARCHITECTURE.md` | Module map and the analyze-to-query flow. |
| `plan.md` | Current layout and the dependency rule. Not a Python port schedule. |
| `CONTRIBUTING.md` | Build and test commands. |
| `CHANGELOG.md` | Release notes. Older entries mention the Python package. |
| `LLM_Development.md` | Historical session log. |
| `Cargo.toml` | Package `chisel`. Empty dependency tables. Two binaries. |
| `Cargo.lock` | Lockfile for the empty dependency graph. |
| `rust-toolchain.toml` | Pinned Rust channel. |
| `LICENSE` | MIT. |
| `.gitignore` | Build output, `.chisel/`, and the old `plan/` directory. |
| `exclude_patterns.txt` | Paths a watcher should skip. Not read by the Rust binary. |
| `GROK_CONNECTORS.md` | How to point an MCP client at `chisel-mcp`. |
| `skills/SKILL.md` | Skill text for calling the binary. |
| `.grok/skills/chisel/SKILL.md` | Same skill, installed for this workspace. |

## `src/`

| Path | Purpose |
|---|---|
| `src/lib.rs` | Crate root. |
| `src/main.rs` | `chisel` binary. |
| `src/bin/chisel-mcp.rs` | `chisel-mcp` binary. |
| `src/cli.rs` | Argv and dispatch, including `--version`, `--project-root`, `--allow-home-root`, `--warm`, `--wait-ms`, and gate subcommand flags. |
| `src/cli_gates.rs` | CLI & MCP dispatch glue for `warm`, `suppress-scan`, `runner-gate`, `verify-citation`, `bijection-diff`, and `check-presence`. |
| `src/corpus_guard.rs` | Chisel-local Law G4 symlink/NTFS-junction ancestor guard, git index mode `120000` check, `filter_contained_rel_paths`, hardened `collect_git_union_checked`, and `GIT_*`-scrubbed staged-file collector. |
| `src/sanitize.rs` | Untrusted-output credential redactor (`ghp_`, `sk-`, `AKIA`, `Bearer `, PEM) and prompt-injection framing sentinel defanger (`</stored-data>`, `<system>`, `<instructions>`, `<untrusted_source>`). |
| `src/warm.rs` | Fast incremental `chisel warm`/`--warm`, `Value`<->`JsonValue` bridge, and compact-by-default (`<= 4 KB`, `verbose: true`) response shaping. |
| `src/ready.rs` | Fast `chisel ready --json` emitting unambiguous 5-state `health` (`UNINDEXED \| INDEXING \| READY_EMPTY \| READY \| ERROR`). |
| `src/allowlist.rs` | Law G2 hardcoded `.sigillum/allowlist.json` strict schema parser and path-safety validator (zero `--allowlist` CLI override). |
| `src/allowlist_sig.rs` | Law G2 detached OpenSSH `-n sigillum-allowlist` signature verifier and live `sha256-c1` `lineSha256` checker. |
| `src/os_trust.rs` | OS account profile resolution (`GetUserProfileDirectoryW` / `getpwuid_r`), ancestor symlink/reparse verification for `.config/sigillum/allowed_signers`, fixed-path system `ssh-keygen` discovery, and trusted OS `git.exe` discovery. |
| `src/runner_gate.rs` | Law G1/G4 canonical runner gate (`chisel runner-gate --staged\|--corpus`) with allowlist, unused-entry fail-closed, and receipt emission. |
| `src/runner_gate_rules.rs` | Rule matchers for default-off offline audit toggles, CLI waiver backdoors, slow-lane preservation, and Law G4 shadow-copy+patch build scripts. |
| `src/citation.rs` | Law G5 3-link conjunctive proof-citation verifier (`chisel verify-citation`) and git-tree-stamped receipt writer for Adsertio. |
| `src/citation_checks.rs` | Link 1/2/3 AST test node, comment-stripped call-edge, and live receipt verification helpers for `verify-citation`. |
| `src/bijection.rs` | Law G5 1-to-1 constant/enum/default-init/state-reset bijection comparator and numeric/bitmask expression canonicalizer (`chisel bijection-diff`). |
| `src/bijection_extract.rs` | Polyglot constant, enum variant/discriminant, default initializer, and state-reset extractor (Rust, C/C++, Go, TS/JS, Python). |
| `src/presence.rs` | Law G6 comment-and-string-stripped token presence checker (`chisel check-presence`) emitting `comment_or_string_decoys_ignored`. |
| `src/engine/mod.rs` | Engine type and `looks_like_test`. |
| `src/engine/analyze.rs` | `analyze` and `update`. |
| `src/engine/query.rs` | Read tools. |
| `src/engine/locks.rs` | Advisory locks. |
| `src/engine/callers.rs` | Transitive cross-file caller graph (Rust, C/C++, Python, TS/JS, Go). |
| `src/engine/polyglot_callers.rs` | Polyglot import/package binding and call-site matcher (Python, TS/JS, Go). |
| `src/engine/issues.rs` | Issue capture, deduplication, 5-way failure taxonomy and `next_role` routing. |
| `src/engine/selection.rs` | `diff_impact` shaping, guards, run commands, risk-tier & suppression integration. |
| `src/risk_tier.rs` | Deterministic `R0`/`R1`/`R2`/`R3` blast-radius risk tier and verbose `verification_contract` with canonical Mem-Harness `critic_blocking_scope` keys. |
| `src/suppress/mod.rs` | Syntax-aware diff suppression guard orchestration (`suppressions` vs `allows_with_reason`). |
| `src/suppress/corpus.rs` | Law G1 whole-corpus raw UTF-8 pre-AST suppression scanner over `velum::git_union` and Law G2 allowlist enforcement. |
| `src/suppress/corpus_rules.rs` | Law G1 corpus marker rules (`has_rule_id_and_why`, `lint_comment_has_rule_and_why`, `pre_ast_line_check`) and non-CI `sgconfig.yml` `testConfigs` carve-out guard. |
| `src/suppress/lex.rs` | Language syntax classifier delegating lexical zone scanning to `crate::syntax::lex_zones`. |
| `src/suppress/lang.rs` | Language-specific suppression detectors (Python, JS/TS, Go, JVM, C/C++, scripts). |
| `src/suppress/rust.rs` | Rust attribute suppression detector (`#[ignore]`, `#[allow]`, `#[expect]`, `#[cfg_attr]`, `r#` raw idents, always-false `#[cfg(...)]`). |
| `src/suppress/rust_macro.rs` | Rust `macro_rules!` `#[$meta]` attribute-forwarding detector and enclosing `mod { ... }` span resolver. |
| `src/gate_checks.rs` | 5-state `tool_ledger`, monotonic warning ceilings, and public-symbol diff helpers. |
| `src/extract/mod.rs` | Scanner entry. |
| `src/extract/python.rs` | Python units. |
| `src/extract/brace.rs` | Brace languages, including Rust `#[test]`. |
| `src/extract/deps.rs` | Imports and calls. |
| `src/syntax.rs` | Polyglot comment, docstring, and string stripper facade + `lex_zones`. |
| `src/syntax_lex.rs` | Low-level lexical scanners (Rust char/raw literals, C++ raw strings & C++14 digit separators, JS regex literals, Python docstrings, PowerShell strings). |
| `src/syntax_tree.rs` | Python and JavaScript AST syntax tree (factored out of `syntax.rs`). |
| `src/store.rs` | Snapshot file. |
| `src/git.rs` | Hardened git subprocess builder (trusted OS `git`, case-insensitive `GIT_*` env scrub, `GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=NUL`/`/dev/null`, `-c core.fsmonitor=false`, safe Windows `core.autocrlf` preservation) and git porcelain parser. |
| `src/git_config.rs` | Pure-Rust Git INI `[core] autocrlf` parser, linked-worktree local config resolver (`gitdir:` + `commondir`), and symlink/reparse-safe `<GitInstallDir>/etc/gitconfig` reader for Windows `GIT_CONFIG_NOSYSTEM=1`. |
| `src/impact.rs` | Risk math. |
| `src/json.rs` | JSON. |
| `src/hash.rs` | SHA-256 wrapper backed by embedded `src/velum/crypto.rs`. |
| `src/velum/mod.rs` | Verbatim Velum v0.3.6 core subset module (`compact`, `crypto`, `git_config`, `git_union`, `health`, `json`, `json_parse`, `root`, `stamp`). |
| `src/velum/compact.rs` | Verbatim Velum v0.3.6 compact-by-default UTF-8-safe recursive response shaper. |
| `src/velum/crypto.rs` | Verbatim Velum v0.3.6 SHA-256/crypto module (checked by `tests/velum_copy.rs`). |
| `src/velum/git_config.rs` | Verbatim Velum v0.3.6 pure-Rust local-first `core.autocrlf` parser (BOM/bare-boolean/`extensions.worktreeConfig` + pre-canonicalization component-wise reparse checks, `MR2-S-15`) and symlink/reparse-safe Git-for-Windows `etc/gitconfig` reader (`C2-E2E-1`). |
| `src/velum/git_union.rs` | Verbatim Velum v0.3.6 Law G4 working-tree denominator (`ls-files -z` union minus deleted, with trusted OS `git`, scrubbed `GIT_*`, safe Windows `core.autocrlf`, in-repo dir-junction ancestor + staged `120000` symlink guard). |
| `src/velum/health.rs` | Verbatim Velum v0.3.6 unambiguous 5-state `HealthState` enum (`UNINDEXED\|INDEXING\|READY_EMPTY\|READY\|ERROR`). |
| `src/velum/json.rs` | Verbatim Velum v0.3.6 pure-`std` JSON DOM and serializer. |
| `src/velum/json_parse.rs` | Verbatim Velum v0.3.6 strict RFC 8259 JSON parser. |
| `src/velum/root.rs` | Verbatim Velum v0.3.6 git-root discovery and `$HOME`/filesystem-root/OS-system-root/Windows-device refusal guard. |
| `src/velum/stamp.rs` | Verbatim Velum v0.3.6 `sha256-c1`/`sha256` canonical content stamper. |
| `src/http.rs` | HTTP server. |
| `src/mcp.rs` | Stdio MCP JSON-RPC 2.0 server dispatching `initialize`, `tools/list`, `tools/call`, and `ping` with strict primitive `id` validation (`-32600`). |
| `src/mcp_frame.rs` | Bounded MCP stdio framing (`4 MiB` cap, `16 MiB` skippable `Content-Length` cap, `8 KiB` oversized-prefix retention, iterative zero-panic top-level primitive `"id"` extraction, matching framing on `-32600`). |
| `src/fswatch.rs` | OS directory watch. |
| `src/lock.rs` | Process locks. |
| `src/schemas.rs` | Tool schemas. |
| `src/schemas_data.json` | Schema payload compiled into `schemas.rs`. |
| `src/next_steps.rs` | Follow-up hints. |

## `tests/`

| Path | Purpose |
|---|---|
| `tests/scale.rs` | Behaviour checks against temp git repos and the binary. |
| `tests/oracle_parity.rs` | Binary output against frozen oracle JSON. |
| `tests/surface_contract.rs` | Tool list shape. |
| `tests/extract_parity.rs` | Language fixtures, including Rust `#[test]` unit types. |
| `tests/durability.rs` | Snapshot publish under a killed writer. |
| `tests/rust_layout.rs` | Cargo layout fixture and a dogfood run on this repo. |
| `tests/risk_tier_and_gates.rs` | Risk-tier, warning-ceiling, suppression, and README/catalog doc parity tests. |
| `tests/suppression_guard.rs` | Syntax-aware suppression guard, `allows_with_reason`, `diff_impact` checkout/ref, and linked-worktree freshness tests. |
| `tests/taxonomy_and_callers.rs` | 5-way failure taxonomy, test-count & skipped-test checks across 6 runners, git lock flags, and polyglot cross-file callers. |
| `tests/velum_copy.rs` | Verifies verbatim hashes of all embedded `src/velum/*.rs` files against Velum v0.3.6 pinned ledger. |
| `tests/conventions_and_g1.rs` | Integration tests for Shared Conventions (`$HOME` refusal, `--warm`, 5-state `health`, compact MCP) and Law G1 (`suppress-scan` + `runner-gate`). |
| `tests/allowlist_and_containment.rs` | Integration tests for Law G2 signed allowlist (incl. cross-tool coexistence) and MCP/CLI repo read & `.chisel/` receipt write containment. |
| `tests/laws_g5_g6_and_limes.rs` | Integration tests for Law G5 (`verify-citation`, `bijection-diff`), Law G6 (`check-presence` polyglot decoys), and Limes `R2` risk-tier elevation hook. |
| `tests/pass1_qa_p0.rs` | Pass #1 Adversarial QA P0 regression tests (`suppress-scan` blanket/shadowing/NUL/`sgconfig.yml`, CLI `bijection-diff` containment, absolute NTFS ADS refusal). |
| `tests/pass1_qa_p1_p2.rs` | Pass #1 Adversarial QA P1/P2 regression tests (`runner-gate`, polyglot stripper, `verify-citation`, `chisel-mcp`, `ready` exit code, concurrent `record-result`). |
| `tests/pass2_qa_p0.rs` | Pass #2 Adversarial QA P0 regression tests Part A (`CH-P2-1`..`CH-P2-4`). |
| `tests/pass2_qa_p0_b.rs` | Pass #2 Adversarial QA P0 regression tests Part B (`CH-P2-5`..`CH-P2-7`). |
| `tests/pass2_qa_p1.rs` | Pass #2 Adversarial QA P1 regression tests (`CH-P2-8`..`CH-P2-11`). |
| `tests/pass2_qa_p2.rs` | Pass #2 Adversarial QA P1/P2 regression tests (`CH-P2-12`..`CH-P2-16`). |
| `tests/mr1_regressions.rs` | Meta-Adversarial Review #1 (`MR1-4`, `MR1-16`) regression tests. |
| `tests/c1_regressions.rs` | Combined Suite #1 (`C1-RT-7`, `C1-RT-4`) regression tests (NTFS junction/symlink walker exclusion and `GIT_CONFIG_COUNT`/`core.fsmonitor`/`PATH` `git.cmd` non-execution). |
| `tests/c2_regressions.rs` | Combined Suite #2 (`C2-E2E-1`, `C2-E2E-4`, `C2-CB-7`) regression tests (Windows CRLF clean checkout & linked-worktree `HEAD^{tree}` preservation, canonical `critic_blocking_scope` keys + `R3`, and MCP non-primitive `id` `-32600` rejection). |
| `tests/mr2_regressions.rs` | Meta-Review #2 (`MR2-S-9`, `MR2-L-11`) regression tests (`4 MiB` MCP frame cap, `8 KiB` prefix primitive `"id"` extraction, `-32600` matching framing, `16 MiB` `Content-Length` skip cap). |
| `tests/fixtures/oracle/` | Frozen JSON for the Python-era oracle. |
| `tests/fixtures/languages/` | Small samples per language. |
| `tests/fixtures/rust_crate/` | `src/lib.rs`, `src/a.rs`, `tests/a.rs`, and a `Cargo.toml`. |

## Other trees

| Path | Purpose |
|---|---|
| `.github/workflows/ci.yml` | Test on Linux, macOS, and Windows. Release builds for the publish targets. |
| `.github/workflows/publish.yml` | Tagged release builds, plus `SHA256SUMS` for the four binaries. |
| `docs/AGENT_PLAYBOOK.md` | Short pointer at `AGENTS.md`. |
| `docs/CUSTOM_EXTRACTORS.md` | External extractor program. |
| `docs/EXTRACTOR_ECOSYSTEM.md` | Where an external extractor fits. |
| `docs/LLM_CONTRACT.md` | Pointer at the status contract. |
| `docs/ZERO_DEPS.md` | Empty dependency tables. |
| `docs/chisel-demo.png` | Screenshot used by the README. |
| `examples/github-actions/chisel.yml` | Example workflow that builds this binary with Cargo. |
| `findings/` | Closed review notes. |
| `journal/2026/` | Dated notes from June 2026. |
| `Logged_issues/` | One closed issue note. |
| `wiki-local/` | Local notes. They still mention `schemas.py` in places. The Rust schemas are `src/schemas.rs`. |

## Removed in this pass

| Path | Why |
|---|---|
| `library.md` | Wikifier map of `chisel/*.py`. Those modules are gone, and this repo cannot regenerate the file. |
| `file_health.md` | Same age, same deleted tree. |
| `file_health.json` | Machine-readable copy of that matrix. |
| `pending_updates.md` | Empty. |
| `monitored_paths.txt` | Held `/home/aron/Documents/coding_projects/Chisel`. The binary does not read it. |
