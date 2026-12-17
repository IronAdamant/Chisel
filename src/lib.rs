//! Chisel: test impact analysis for coding agents. Zero crates.

pub mod capture;
pub mod cargo;
pub mod cli;
pub mod cli_text;
pub mod engine;
pub mod extract;
pub mod fswatch;
pub mod gate_checks;
pub mod git;
pub mod hash;
pub mod history;
pub mod http;
pub mod impact;
pub mod json;
pub mod lock;
pub mod mcp;
pub mod next_steps;
pub mod ready;
pub mod risk_tier;
pub mod run_cmd;
pub mod schemas;
pub mod store;
pub mod suppress;
pub mod syntax;
pub mod test_output;
pub mod tool_groups;
pub mod velum;

pub use engine::Engine;
pub use schemas::TOOL_NAMES;
