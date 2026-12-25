# Chisel

**Smart test selection, blast-radius risk analysis, and automatic failure tracking for AI coding assistants.**

---

## Why Chisel Exists (Plain-English Overview)

### The problem
After an AI coding assistant edits your code, it faces a costly tradeoff:
- **Run the entire test suite every time** — burning minutes (or hours) of wait time and compute on every small change.
- **Guess which tests to run** — missing a subtle downstream test that breaks, failing to notice a high-risk security or auth edit, or accepting a misleading "green" run where zero tests actually ran or a warning check was silently silenced.

### How Chisel fixes it
Chisel builds a local map of your code, your tests, and your Git history right on your machine. Whenever an AI assistant finishes an edit, Chisel answers the questions that keep quality high and feedback loops fast:

- **"Which exact tests do I need to run for what I just changed?"** Chisel traces which tests call the changed code — and which functions call *that* code — then hands the assistant narrow, ready-to-run test commands.
- **"How risky is this change?"** Chisel scores every file from real churn, coupling, coverage gaps, and ownership, and assigns a clear risk tier (`R0` low, `R1` elevated, `R2` high-risk critical) so high-impact edits automatically trigger stricter review and verification rules.
- **"Did anything sneak past our safety checks?"** Chisel flags newly added lint/test/secret-scanner bypass comments directly in the diff, refuses "passing" test runs that executed zero tests or skipped tests, and enforces warning ceilings so legacy warning counts can only go down, never up.
- **"What failed, why did it break, and who knows this code?"** With zero AI tokens spent, Chisel automatically captures test failures, groups duplicates, ranks the most likely suspect code changes, classifies the failure type (regression, flake, environment/fixture issue, etc.), and closes the issue automatically the moment the test passes again.

![Chisel analyzing a real project: risk map, churn, ownership, test gaps](docs/chisel-demo.png)

### Everyday examples

1. **Seconds instead of minutes after an edit:** You tweak a helper function in a 1,000-file repository. Your AI assistant calls `diff_impact`, gets the 6 exact tests that reach that helper (including indirect callers and guard tests), and runs them in seconds instead of running the entire suite.
2. **Catching risky changes before merge:** A small edit touches an authentication check or a secret-scanner ignore file. Chisel automatically elevates the change to `R2` high-risk, explains why, and lists the exact verification checks required before shipping.
3. **Stopping silent bypasses:** If a diff introduces `#[allow(...)]`, `@ts-ignore`, `# noqa`, `gitleaks:allow`, or `.skip(`, Chisel flags the exact file and line in `suppressions[]` and marks the suppression guard `FAIL` in the honest tool ledger.
4. **Zero-token bug memory:** Every time a test fails in Claude Code or Antigravity (AGY), Chisel's lightweight hook logs the failure, identifies which recently changed code likely broke it, remembers flaky passes, and shows the next session what is currently broken in two lines.

### Key benefits
- **Faster, smarter test runs:** Runs the right tests on every edit while proving which impacted tests have (or haven't) passed on the exact current code.
- **Honest quality gates:** Never turns missing tools, skipped tests, or silent suppressions into a fake green pass.
- **Always up to date:** Automatically catches up with new commits and works seamlessly across parallel Git worktrees.
- **Zero third-party dependencies:** One self-contained Rust executable built purely from the Rust standard library — MIT licensed, offline, and fast.

*For architecture, MCP tool catalog, risk-tier contracts, CLI reference, and benchmarks, see the [Technical Reference](#technical-reference) below. Are you an AI coding agent working in or with this repository? Start with [AGENTS.md](AGENTS.md).*

---

## Technical Reference

Chisel (`v0.28.0`) is the **test impact analysis, blast-radius risk-tiering, honest gate ledger, and zero-token failure-issue tracking engine** in the IronAdamant suite. It ships as one std-only Rust binary (`chisel`, `chisel-mcp`) with **zero third-party crates** (`Cargo.toml` keeps empty dependency tables; `Cargo.lock` contains strictly 1 package), MIT licensed.

> **For AI coding agents:** See [AGENTS.md](AGENTS.md) for the single-file operational contract, status codes, module map, invariants, Section 2 schemas, and scale rules; [skills/SKILL.md](skills/SKILL.md) for the ready-made agent skill.

### Install

Download a release binary for Linux (musl), macOS (`arm64`/`x64`), or Windows from [GitHub Releases](https://github.com/IronAdamant/Chisel/releases), verify against `SHA256SUMS`, put `chisel` on your `PATH`, and ensure `git` is installed. Or build from source:

```bash
git clone https://github.com/IronAdamant/Chisel.git
cd Chisel
cargo build --release --locked        # binaries: target/release/chisel, target/release/chisel-mcp
```

On Windows without MSVC Build Tools: `cargo +stable-x86_64-pc-windows-gnu build --release` (add `RUSTFLAGS="-C link-self-contained=yes"` with llvm-mingw).

### Connect an MCP client

Add to `.mcp.json` (or `~/.claude.json`):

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

Without `CHISEL_PROJECT_DIR`, Chisel uses the git root of the working directory; started outside git, it scans nothing and requires `project_dir` per call. The snapshot lives at `<project>/.chisel/store` (`CHISEL_STORAGE_DIR` overrides). `chisel serve --port 8377` exposes a separate local JSON HTTP API (`GET /health`, `GET /tools`, `POST /call`), not MCP.

- **Zero setup & automatic freshness:** The first read tool call on an un-analyzed project analyzes it first (`analyzed_first`), and any read call after commits catches the snapshot up to `HEAD` before answering (`map_refreshed`; or `map_age` if still catching up). Over MCP, long jobs wait up to `CHISEL_MCP_WAIT_SECS` (default 90 s on first analysis/auto-update; `waitSeconds` returns early with `job_id` for `job_status`; hard cap `CHISEL_JOB_TIME_LIMIT_SECS` = 6 hours).
- **Worktrees:** Pass `worktree_root` (CLI `--worktree`) or run inside a linked worktree to query an overlay under `.chisel/overlays/<hash>/` without mutating main's snapshot.
- **Readiness:** `chisel ready --json` answers in milliseconds (`ready`, `empty`, `missing`, `building`, `damaged`; a map behind HEAD stays `ready` because the next read refreshes it).

### CLI in 30 seconds

```bash
chisel analyze .                                       # build snapshot once (read calls keep it at HEAD)
chisel diff-impact --json                              # ranked tests, risk_tier, suppressions[]
chisel diff-impact --since main                        # all changes since merge-base with main
chisel diff-impact --worktree /path/to/wt              # answer for a linked worktree from main's snapshot
chisel suggest-tests src/engine/analyze.rs             # ranked tests for one file
chisel triage                                          # risky files, R0/R1/R2 risk_tier, gaps, stale tests
chisel run -- pytest tests/                            # run tests, check counts, capture issues
chisel warning-ceiling --scope lint --count 4 --json   # monotonic warning burn-down ratchet
chisel hook-install --host agy --write                 # install AGY capture/brief hooks (or omit --host for Claude)
chisel ready --json                                    # one-line readiness check
```

With `--json`, branch on `status`: `error` and `git_error` exit 1, usage errors exit 2, everything else exits 0.

### Key verification & intelligence features

- **Deterministic `R0`/`R1`/`R2` blast-radius risk tiers (`src/risk_tier.rs`):** Emitted on `diff_impact`, `risk_map`, and `triage` with `risk_tier` and `elevation_reasons` (combining 6-signal risk scores with sensitive-path, secret-scanner config, public-API-with-callers, import-cycle, and diff-content rules). Pass `verbose: true` (`--verbose`) to `diff_impact` to include `verification_contract` (`required_oracles` naming only real tools/commands, plus plain-named `critic_blocking_scope`) and `tool_ledger`.
- **Syntax-aware diff suppression guard (`src/suppress/`):** Scans only what the diff adds across Rust, Python, JS/TS, Go, JVM, C/C++, and scripts; ignores markers inside strings, comments, prose, and iterator `.skip(`/`skip_while`/`step_by` calls. Reports `suppressions: [{file, line, kind, text}]` (test skips, bare `#[allow]`/`#[expect]`, lint comments, hook bypasses, secret-scan allows) and lists Rust allows with `reason = "..."` separately in `allows_with_reason`.
- **5-state `tool_ledger` (`src/gate_checks.rs`):** Uniform `{tool, status, evidence}` entries (`PASS`, `FAIL`, `NOT_INSTALLED`, `UNSUPPORTED_ENV`, `NOT_RUN`) emitted across `chisel run`, `warning-ceiling`, and `diff_impact --verbose`.
- **Monotonic warning ceiling ratchet (`chisel warning-ceiling`):** Records baseline warning counts per scope, ratchets down automatically on reduction, and exits 1 if observed warnings exceed the ceiling.
- **5-way failure taxonomy & `next_role` routing (`src/engine/issues.rs`):** Classifies failures into `deterministic_regression`, `intermittent_flake`, `mutation_survivor`, `slo_regression`, or `harness_or_fixture_defect` with deterministic `next_role` (`builder`, `runner`, `debugger`, `coordinator`, `human`), emitted on `issues` (both `all=false` and `all=true`) and `issue`.
- **Test count checking & skipped tests (`src/test_output.rs`, `src/run_cmd.rs`):** Parses `executed`, `passed`, `failed`, `skipped`, and up to 10 `skipped_tests` names (`skipped_more` if more) across 6 runners (cargo test, pytest, Jest, Vitest, go test, node:test). Fails closed on 0 executed tests; green runs with skipped tests exit 0 by default and fail when `--strict-skips` is passed.
- **Polyglot transitive callers (`src/engine/callers.rs`, `src/engine/polyglot_callers.rs`):** Cross-file caller graph resolution across **Rust, C/C++, Python, TS/JS, and Go**.
- **Git lock hygiene & AGY host support:** Read-only `git` subprocesses pass `--no-optional-locks` and `GIT_OPTIONAL_LOCKS=0` (`src/git.rs`); `chisel capture --hook` supports AGY camelCase `PostToolUse` payloads + transcript fallback; `chisel hook-install --host agy` configures `.agents/hooks.json`; `GEMINI.md` fallback for `agent-tools` group config (`src/tool_groups.rs`).

### MCP tools

Chisel exposes **34 MCP tools** across **7 groups** (**27 read-only** tools carrying `readOnlyHint: true`; **26 exposed** in the default Mem-Harness profile with `locks`, `start_job`, and `optimize_storage` disabled).

| Tool | Answers |
|---|---|
| `analyze`, `update` | Build or incrementally refresh the snapshot; block until done (`waitSeconds` returns early `job_id`). `job_status` waits for a job; `cancel_job` stops one; `start_job` queues without waiting. |
| `diff_impact` | Which tests to run for what changed? Changed tests first, then direct and transitive callers (Rust, C/C++, Python, TS/JS, Go), guard tests (`guards`), narrow `run` commands, `checkout`/`base_ref`/`head`, deterministic `risk_tier` (`R0`/`R1`/`R2`), `suppressions[]` (`allows_with_reason[]` apart), `tested_on_tree`/`not_run_on_tree`; `verbose: true` adds `verification_contract` and `tool_ledger`. |
| `impact`, `suggest_tests` | Which tests cover specified files, ranked? |
| `triage`, `risk_map`, `test_gaps` | Where is risk: churn, coupling, coverage gaps, single-author code, flaky trends, plus deterministic `risk_tier` (`R0`/`R1`/`R2`), `elevation_reasons`, and `verification_contract`? |
| `churn`, `coupling`, `history` | How often does code change, and what changes together? `coupling` with `branches` (`--branches`) finds files edited across two or more live branches. |
| `ownership`, `who_reviews` | Who authored and maintains this code? |
| `stale_tests` | Which tests reference code that no longer exists? |
| `record_result`, `stats`, `optimize_storage` | Record test outcomes (git `tree`, `dirty`, OS, Adsertio `evidence` pointer, auto-issue open/close/flaky), inspect counts / `not_passed_since` / `not_run_on`, compact snapshot. |
| `issues`, `issue`, `trace` | Open/flaky failures classified into 5 deterministic failure classes with `next_role` routing, ranked suspects, and fix history. |
| `acquire_file_lock` (+ 5 lock tools) | Advisory locks with `purpose` notes so parallel agents coordinate edits. |
| `suppress_scan`, `runner_gate` | Law G1/G2/G4 whole-corpus pre-AST suppression scan, default-off offline audit gate / CLI waiver / shadow-copy checks, and hardcoded `.sigillum/allowlist.json` verification. |
| `verify_citation`, `bijection_diff`, `check_presence` | Law G5 3-link conjunctive proof-citation verification (with git-tree-stamped receipt) + 1-to-1 constant/enum/initializer bijection diff; Law G6 comment-and-string-stripped positive presence checks. |

### Tool groups

Every MCP tool belongs to one group. `CHISEL_TOOLS` (allowlist, `all` allowed) and `CHISEL_DISABLE` (applied after `CHISEL_TOOLS`) filter the MCP listing only; `core` is always on; CLI is unaffected. Unknown names or disabling `core` in env vars exit 2 at startup; calling a hidden tool returns `isError` naming the switch to change. Under `MEM_HARNESS=1`, hints prefix tool names with `MEM_HARNESS_TOOL_PREFIX` and never name hidden tools.

| Group | Tools | Overlaps with |
|---|---|---|
| `core` (always on) | `analyze`, `update`, `diff_impact`, `impact`, `suggest_tests`, `record_result`, `stats`, `job_status`, `cancel_job` | none |
| `risk` | `risk_map`, `test_gaps`, `triage`, `stale_tests` | none |
| `history` | `churn`, `ownership`, `coupling`, `history`, `who_reviews` | other suite tools' git history lookups |
| `maintenance` | `start_job`, `optimize_storage` | none |
| `locks` | `acquire_file_lock`, `release_file_lock`, `refresh_file_lock`, `check_file_lock`, `check_locks`, `list_file_locks` | Trammel step claims, CoordinationHub leases |
| `issues` | `issues`, `issue`, `trace` | none |
| `gates` | `suppress_scan`, `runner_gate`, `verify_citation`, `bijection_diff`, `check_presence` | none |

```json
"env": {"CHISEL_DISABLE": "locks,history"}
```

#### Choosing groups & always-run guards (for agents)

Configure per project in the root `AGENTS.md` (or `GEMINI.md` fallback when `AGENTS.md` is absent); Chisel live-reloads changes via `notifications/tools/list_changed`:

````markdown
```agent-tools
chisel: disable locks, history
```
````

Declare guard tests that no call graph reaches in the same block (`diff_impact` emits them in `guards` with `source: always_run`, alongside auto-detected `reads_source` guards for `env!("CARGO_MANIFEST_DIR")` / `include_str!`):

````markdown
```agent-tools
chisel: always-run crates/app/src/**, scripts/*.py -> crates/app/tests/disk_guard.rs, crates/app/tests/tools.rs:catalog_lists_every_tool
```
````

Bad file lines warn in `initialize` and `stats` (never fatal); env vars override file lines key-by-key. See [AGENTS.md](AGENTS.md#choosing-groups).

### Issues & zero-token traceability

A `PostToolUse` hook pipes test runs (cargo test, pytest, Jest, Vitest, go test, node:test) into `chisel capture --hook`, deduplicating failures, ranking suspect code changes via test edges + git history, classifying into the 5-way taxonomy (`failure_class` + `next_role`), and auto-closing when the test passes again. `chisel hook-install --write` installs into `.claude/settings.local.json` (`--host agy --write` installs into `.agents/hooks.json`):

```json
{"hooks": {
  "PostToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "chisel capture --hook"}]}],
  "SessionStart": [{"hooks": [{"type": "command", "command": "chisel issues --brief"}]}]
}}
```

Without hooks, `chisel run [--strict-skips] -- <test command>` executes tests, checks test counts, reports skipped names, emits `tool_ledger` in `--json` mode, and captures results identically.

### How it works

1. **Scan (`src/extract/`):** Lists code via `git --no-optional-locks ls-files` and extracts functions, classes, and tests across Python, JS/TS, Go, Rust, Java, Kotlin, C#, C/C++, Swift, PHP, Ruby, and Dart (built-in syntax scanners, no tree-sitter).
2. **Link (`src/engine/resolve.rs`, `callers.rs`, `polyglot_callers.rs`):** Resolves test calls/imports to code units (type/path-aware for Rust, Cargo-workspace-scoped) and walks transitive callers (`depth` 1–3) across Rust, C/C++, Python, TS/JS, and Go.
3. **Mine Git (`src/history.rs`, `src/engine/history_churn.rs`):** Replays git's `-L` and blame rules in-process over a single batched `git log --numstat` + `git log -p` stream.
4. **Store (`src/store.rs`):** Atomic temp-file + fsync + rename to `.chisel/store` under a cross-process lock; worktree overlays live under `.chisel/overlays/<hash>/`.
5. **Gate & Answer (`src/risk_tier.rs`, `src/gate_checks.rs`, `src/engine/selection.rs`):** Evaluates `R0`/`R1`/`R2` risk tiers, diff suppressions, honest `tool_ledger`, and compact ranked test commands. Scores are heuristics — inspect `_meta.uniform_components` before trusting composite risk scores.

### Benchmarks

Measured on Linux 6.12.94+, 4 vCPUs, Xeon, 15.6 GiB RAM, Rust 1.97.0, 5 runs, median ms (min–max). Small = 2-file Python sample; large = Django (~1,000 code files + 80 test modules, 829 test units). Full log in [`scripts/benchmark_results.md`](scripts/benchmark_results.md); reproduce with `cargo run --release --example benchmark_parity`.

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

### Build, lint & test commands

```bash
cargo fmt --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --release --locked
```

### Further documentation & license

- **[AGENTS.md](AGENTS.md)** — Single-file agent guide (architecture map, statuses, invariants, schemas, sharding, scale limits)
- [ARCHITECTURE.md](ARCHITECTURE.md), [docs/AGENT_PLAYBOOK.md](docs/AGENT_PLAYBOOK.md), [docs/LLM_CONTRACT.md](docs/LLM_CONTRACT.md), [docs/CUSTOM_EXTRACTORS.md](docs/CUSTOM_EXTRACTORS.md), [docs/ZERO_DEPS.md](docs/ZERO_DEPS.md)

MIT. See [LICENSE](LICENSE).
