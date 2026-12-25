//! CLI and MCP dispatch glue for Law G1/G2/G4/G5/G6 gate commands:
//! `suppress-scan`, `runner-gate`, `verify-citation`, `bijection-diff`, and `check-presence`.
//!
//! Extracted as a focused `<500` LOC sibling module to avoid bloating legacy `cli.rs`
//! and `engine/query.rs`.

use crate::bijection;
use crate::citation::{self, CitationSpec};
use crate::cli::Args;
use crate::json::{self, Value};
use crate::presence;
use crate::runner_gate;
use crate::suppress::corpus;
use crate::syntax::StripMode;
use std::path::Path;

/// Dispatch a CLI gate subcommand (`suppress-scan`, `runner-gate`, `verify-citation`,
/// `bijection-diff`, `check-presence`). Returns `Some(Result<exit_code, err>)` when handled.
pub fn try_run_cli(args: &Args) -> Option<Result<i32, String>> {
    match args.command.as_str() {
        "warm" => Some(crate::warm::run_warm(args)),
        "suppress-scan" => Some(run_suppress_scan(args)),
        "runner-gate" => Some(run_runner_gate(args)),
        "verify-citation" => Some(run_verify_citation(args)),
        "bijection-diff" => Some(run_bijection_diff(args)),
        "check-presence" => Some(run_check_presence(args)),
        _ => None,
    }
}

fn emit_json_or_text(
    json_out: bool,
    verbose: bool,
    value: &Value,
    text: &str,
) -> Result<(), String> {
    if json_out {
        let shaped =
            crate::warm::compact_value(value.clone(), verbose, crate::warm::COMPACT_MAX_BYTES);
        let pretty = json::to_string_pretty(&shaped).map_err(|e| e.message)?;
        if verbose || pretty.len() <= 4096 {
            println!("{pretty}");
        } else {
            println!("{}", json::to_string(&shaped).map_err(|e| e.message)?);
        }
    } else {
        println!("{text}");
    }
    Ok(())
}

/// Ephemeral OS-temp `--self-test` negative-control harness for `chisel suppress-scan` (Law G1).
/// Never writes any fixture into the target repository.
fn run_suppress_self_test(args: &Args) -> Result<i32, String> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = std::env::temp_dir().join(format!(
        "chisel-suppress-self-test-{}-{stamp}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join("src")).map_err(|e| format!("self-test mkdir: {e}"))?;
    let mut init_cmd = crate::git::safe_git_command(false);
    let init = init_cmd
        .args(["init", "-q"])
        .current_dir(&tmp)
        .output()
        .map_err(|e| format!("self-test git init: {e}"))?;
    if !init.status.success() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err("self-test git init failed".into());
    }
    std::fs::write(
        tmp.join("src/fixture.rs"),
        "// ast-grep-ignore: negative-control\npub fn f() -> i32 { 1 }\n",
    )
    .map_err(|e| format!("self-test write: {e}"))?;
    let report = corpus::scan_corpus(&tmp, true);
    let _ = std::fs::remove_dir_all(&tmp);
    let detected = !report.passed()
        && report
            .violations
            .iter()
            .any(|v| v.rule_id == "law-g1.pre-ast-inline-ignore");
    let body = Value::object(vec![
        ("schema_version".into(), Value::Int(1)),
        (
            "status".into(),
            Value::String(if detected { "pass" } else { "fail" }.into()),
        ),
        ("self_test".into(), Value::Bool(true)),
        ("detected_negative_control".into(), Value::Bool(detected)),
        (
            "violations_detected".into(),
            Value::Int(report.violations.len() as i64),
        ),
    ]);
    emit_json_or_text(
        args.json,
        args.verbose,
        &body,
        &format!(
            "suppress-scan --self-test: {} (detected_negative_control={detected})",
            if detected { "pass" } else { "fail" }
        ),
    )?;
    Ok(if detected { 0 } else { 1 })
}

fn run_suppress_scan(args: &Args) -> Result<i32, String> {
    if args.self_test {
        return run_suppress_self_test(args);
    }
    if let Some(msg) = &args.no_project {
        return emit_root_refusal(args, "suppress-scan", msg);
    }
    let report = corpus::scan_corpus(&args.project_dir, args.allow_home_root);
    let value = report.to_value();
    let summary = format!(
        "suppress-scan: {} (scanned={}, skipped={}, violations={}, allowlist={})",
        report.status,
        report.denominator.scanned_file_count,
        report.denominator.skipped_file_count,
        report.violations.len(),
        report.allowlist_status
    );
    emit_json_or_text(args.json, args.verbose, &value, &summary)?;
    if !args.json && !report.passed() {
        for (rule, count) in &report.rule_breakdown {
            eprintln!("  {rule}: {count}");
        }
    }
    Ok(if report.passed() { 0 } else { 1 })
}

fn run_runner_gate(args: &Args) -> Result<i32, String> {
    if let Some(msg) = &args.no_project {
        return emit_root_refusal(args, "runner-gate", msg);
    }
    let write_path = args.write_receipt.as_deref();
    let report = runner_gate::run_runner_gate(
        &args.project_dir,
        args.storage_dir.as_deref(),
        args.staged,
        args.allow_home_root,
        write_path,
    );
    let value = report.to_value();
    let summary = format!(
        "runner-gate ({}): {} (scanned={}, runners={}, skipped={}, violations={}, allowlist={})",
        report.scope,
        report.status,
        report.scanned_files,
        report.runners_scanned,
        report.skipped_files,
        report.violations.len(),
        report.allowlist_status
    );
    emit_json_or_text(args.json, args.verbose, &value, &summary)?;
    if !args.json && !report.passed() {
        for (rule, count) in &report.rule_breakdown {
            eprintln!("  {rule}: {count}");
        }
    }
    Ok(if report.passed() { 0 } else { 1 })
}

fn run_verify_citation(args: &Args) -> Result<i32, String> {
    if let Some(msg) = &args.no_project {
        return emit_root_refusal(args, "verify-citation", msg);
    }
    let spec = if let Some(cit) = args
        .citation
        .as_deref()
        .or_else(|| args.positionals.first().map(String::as_str))
    {
        CitationSpec::parse(cit)?
    } else {
        let test_raw = args.test_spec.as_deref().ok_or(
            "verify-citation requires --citation or --test <file::symbol> --target <file::symbol>",
        )?;
        let target_raw = args
            .target_spec
            .as_deref()
            .ok_or("verify-citation requires --target <file::symbol>")?;
        let (test_file, test_symbol) = citation::split_file_symbol(test_raw)?;
        let (target_file, target_symbol) = citation::split_file_symbol(target_raw)?;
        CitationSpec {
            test_file,
            test_symbol,
            target_file,
            target_symbol,
            receipt_hint: None,
        }
    };
    let report = citation::verify_citation(
        &args.project_dir,
        args.storage_dir.as_deref(),
        &spec,
        args.receipt.as_deref(),
        args.write_receipt.as_deref(),
        args.allow_home_root,
    );
    let value = report.to_value();
    let summary = format!(
        "verify-citation: {} ({}; executed={})",
        report.status, report.citation, report.live_executed_count
    );
    emit_json_or_text(args.json, args.verbose, &value, &summary)?;
    Ok(if report.passed() { 0 } else { 1 })
}

fn run_bijection_diff(args: &Args) -> Result<i32, String> {
    if let Some(msg) = &args.no_project {
        if msg.contains("home directory")
            || msg.contains("filesystem root")
            || msg.contains("unsafe path rejected")
            || msg.contains("invalid path")
        {
            return emit_root_refusal(args, "bijection-diff", msg);
        }
    }
    let ref_raw = args
        .git_ref
        .as_deref()
        .or_else(|| args.positionals.first().map(String::as_str))
        .ok_or("bijection-diff requires --ref <path>")?;
    let target_raw = args
        .target_spec
        .as_deref()
        .or_else(|| args.positionals.get(1).map(String::as_str))
        .ok_or("bijection-diff requires --target <path>")?;
    let ref_abs = match crate::allowlist_sig::resolve_contained_read(
        &args.project_dir,
        ref_raw,
        "ref_path",
    ) {
        Ok(p) => p,
        Err(msg) => return emit_root_refusal(args, "bijection-diff", &msg),
    };
    let target_abs = match crate::allowlist_sig::resolve_contained_read(
        &args.project_dir,
        target_raw,
        "target_path",
    ) {
        Ok(p) => p,
        Err(msg) => return emit_root_refusal(args, "bijection-diff", &msg),
    };
    let report = bijection::bijection_diff(&ref_abs, &target_abs, args.normalize_names);
    let value = report.to_value();
    let summary = format!(
        "bijection-diff: {} (matched={}, missing={}, extra={}, mismatches={})",
        report.status,
        report.matched_count,
        report.missing_in_target.len(),
        report.extra_in_target.len(),
        report.value_mismatches.len()
    );
    emit_json_or_text(args.json, args.verbose, &value, &summary)?;
    Ok(if report.passed() { 0 } else { 1 })
}

fn run_check_presence(args: &Args) -> Result<i32, String> {
    if let Some(msg) = &args.no_project {
        return emit_root_refusal(args, "check-presence", msg);
    }
    let mode = match args.presence_mode.as_deref() {
        Some(m) => StripMode::parse(m)?,
        None => StripMode::CodeOnly,
    };
    let mut files = args.files_arg.clone();
    files.extend(args.positionals.iter().cloned());
    let report = presence::check_presence(
        &args.project_dir,
        &files,
        &args.require_tokens,
        mode,
        args.allow_home_root,
    );
    let value = report.to_value();
    let summary = format!(
        "check-presence ({}): {} (matches={}, decoys_ignored={}, missing={})",
        report.mode.as_str(),
        report.status,
        report.matches.len(),
        report.comment_or_string_decoys_ignored,
        report.missing.len()
    );
    emit_json_or_text(args.json, args.verbose, &value, &summary)?;
    Ok(if report.passed() { 0 } else { 1 })
}

fn emit_root_refusal(args: &Args, cmd: &str, msg: &str) -> Result<i32, String> {
    let body = Value::object(vec![
        ("status".into(), Value::String("error".into())),
        ("message".into(), Value::String(msg.to_string())),
    ]);
    emit_json_or_text(args.json, true, &body, &format!("Error ({cmd}): {msg}"))?;
    Ok(1)
}

/// Dispatch new read-only MCP gate tools (`suppress_scan`, `runner_gate`,
/// `verify_citation`, `bijection_diff`, `check_presence`).
pub fn try_dispatch_mcp(
    name: &str,
    project_dir: &Path,
    storage_dir: &Path,
    allow_home_root: bool,
    args: &Value,
) -> Option<Result<Value, String>> {
    match name {
        "suppress_scan" => {
            let report = corpus::scan_corpus(project_dir, allow_home_root);
            Some(Ok(report.to_value()))
        }
        "runner_gate" => {
            let staged = args
                .get("staged")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let write_receipt = match args
                .get("write_receipt")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
            {
                Some(raw) => match crate::allowlist_sig::resolve_contained_receipt_write(
                    project_dir,
                    Some(storage_dir),
                    raw,
                ) {
                    Ok(safe) => Some(safe),
                    Err(e) => return Some(Err(e)),
                },
                None => None,
            };
            let report = runner_gate::run_runner_gate(
                project_dir,
                Some(storage_dir),
                staged,
                allow_home_root,
                write_receipt.as_deref(),
            );
            Some(Ok(report.to_value()))
        }
        "verify_citation" => {
            let spec = if let Some(cit) = args.get("citation").and_then(|v| v.as_str()) {
                match CitationSpec::parse(cit) {
                    Ok(s) => s,
                    Err(e) => return Some(Err(e)),
                }
            } else {
                let test_file = args.get("test_file").and_then(|v| v.as_str()).unwrap_or("");
                let test_symbol = args
                    .get("test_symbol")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let target_file = args
                    .get("target_file")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let target_symbol = args
                    .get("target_symbol")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if test_file.is_empty()
                    || test_symbol.is_empty()
                    || target_file.is_empty()
                    || target_symbol.is_empty()
                {
                    return Some(Err(
                        "verify_citation requires citation or test_file+test_symbol+target_file+target_symbol"
                            .into(),
                    ));
                }
                CitationSpec {
                    test_file: test_file.replace('\\', "/"),
                    test_symbol: test_symbol.to_string(),
                    target_file: target_file.replace('\\', "/"),
                    target_symbol: target_symbol.to_string(),
                    receipt_hint: None,
                }
            };
            if let Err(e) = crate::allowlist_sig::resolve_contained_read(
                project_dir,
                &spec.test_file,
                "test_file",
            ) {
                return Some(Err(e));
            }
            if let Err(e) = crate::allowlist_sig::resolve_contained_read(
                project_dir,
                &spec.target_file,
                "target_file",
            ) {
                return Some(Err(e));
            }
            let receipt = match args
                .get("receipt")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .or(spec.receipt_hint.as_deref())
            {
                Some(raw) => {
                    match crate::allowlist_sig::resolve_contained_read(project_dir, raw, "receipt")
                    {
                        Ok(safe) => Some(safe),
                        Err(e) => return Some(Err(e)),
                    }
                }
                None => None,
            };
            let write_receipt = match args
                .get("write_receipt")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
            {
                Some(raw) => match crate::allowlist_sig::resolve_contained_receipt_write(
                    project_dir,
                    Some(storage_dir),
                    raw,
                ) {
                    Ok(safe) => Some(safe),
                    Err(e) => return Some(Err(e)),
                },
                None => None,
            };
            let report = citation::verify_citation(
                project_dir,
                Some(storage_dir),
                &spec,
                receipt.as_deref(),
                write_receipt.as_deref(),
                allow_home_root,
            );
            Some(Ok(report.to_value()))
        }
        "bijection_diff" => {
            let ref_raw = args
                .get("ref_path")
                .or_else(|| args.get("ref"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let target_raw = args
                .get("target_path")
                .or_else(|| args.get("target"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if ref_raw.is_empty() || target_raw.is_empty() {
                return Some(Err(
                    "bijection_diff requires ref_path and target_path".into()
                ));
            }
            let ref_abs = match crate::allowlist_sig::resolve_contained_read(
                project_dir,
                ref_raw,
                "ref_path",
            ) {
                Ok(p) => p,
                Err(e) => return Some(Err(e)),
            };
            let target_abs = match crate::allowlist_sig::resolve_contained_read(
                project_dir,
                target_raw,
                "target_path",
            ) {
                Ok(p) => p,
                Err(e) => return Some(Err(e)),
            };
            let normalize = args
                .get("normalize_names")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let report = bijection::bijection_diff(&ref_abs, &target_abs, normalize);
            Some(Ok(report.to_value()))
        }
        "check_presence" => {
            let files: Vec<String> = args
                .get("files")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let mut required: Vec<String> = args
                .get("require")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            if let Some(single) = args.get("require_token").and_then(|v| v.as_str()) {
                required.push(single.to_string());
            }
            let mode = match args.get("mode").and_then(|v| v.as_str()) {
                Some(m) => match StripMode::parse(m) {
                    Ok(parsed) => parsed,
                    Err(e) => return Some(Err(e)),
                },
                None => StripMode::CodeOnly,
            };
            let report =
                presence::check_presence(project_dir, &files, &required, mode, allow_home_root);
            Some(Ok(report.to_value()))
        }
        _ => None,
    }
}
