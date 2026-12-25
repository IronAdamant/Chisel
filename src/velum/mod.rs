//! Verbatim subset of Velum v0.3.6 core modules (`src/velum_core/`),
//! verified by `velum embed-check src/velum` and `tests/velum_copy.rs`.
#![allow(dead_code)]

pub mod compact;
pub mod crypto;
pub mod git_config;
pub mod git_union;
pub mod health;
pub mod json;
pub mod json_parse;
pub mod root;
pub mod stamp;
