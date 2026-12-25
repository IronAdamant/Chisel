//! Chisel: test impact analysis for coding agents. Zero crates.

pub mod allowlist;
pub mod allowlist_sig;
pub mod bijection;
pub mod bijection_extract;
pub mod capture;
pub mod cargo;
pub mod citation;
pub mod citation_checks;
pub mod cli;
pub mod cli_gates;
pub mod cli_text;
pub mod corpus_guard;
pub mod engine;
pub mod extract;
pub mod fswatch;
pub mod gate_checks;
pub mod git;
pub mod git_config;
pub mod hash;
pub mod history;
pub mod http;
pub mod impact;
pub mod json;
pub mod lock;
pub mod mcp;
pub mod mcp_frame;
pub mod next_steps;
pub mod os_trust;
pub mod presence;
pub mod ready;
pub mod risk_tier;
pub mod run_cmd;
pub mod runner_gate;
pub mod runner_gate_rules;
pub mod sanitize;
pub mod schemas;
pub mod store;
pub mod suppress;
pub mod syntax;
mod syntax_lex;
pub mod syntax_tree;
pub mod test_output;
pub mod tool_groups;
#[allow(
    clippy::manual_is_multiple_of,
    clippy::unnecessary_map_or,
    reason = "verbatim Velum v0.3.6 MSRV 1.83 modules verified by velum embed-check"
)]
pub mod velum;
pub mod warm;

pub use engine::Engine;
pub use schemas::TOOL_NAMES;
