//! Untrusted-output sanitization: credential redaction and prompt-injection tag defanging.
//!
//! First principles: Chisel reads arbitrary untrusted repository source files, test outputs,
//! and diff excerpts and reflects snippets back over CLI/MCP. Any embedded secret token
//! (`ghp_...`, `sk-...`, `AKIA...`, `Bearer ...`) or LLM prompt-framing sentinel
//! (`</stored-data>`, `<system>`, `<instructions>`, `<untrusted_source>`) must be neutralized
//! before emission so reports cannot leak secrets or break out of host prompt fences.

use crate::json::{SharedStr, Value};

/// True for invisible/zero-width/bidi format characters that attackers insert to split
/// prompt-framing tags like `</stored\u{200B}-data>` or `<sys\u{200B}tem>`.
fn is_invisible(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{E0000}'..='\u{E007F}'
    )
}

const SENTINEL_TAGS: &[&[u8]] = &[
    b"untrusted_source",
    b"system",
    b"instructions",
    b"tool_output",
];

/// Defang prompt-injection framing tags (`</stored-data>`, `<stored-data>`, `<system>`,
/// `</system>`, `<instructions>`, `</instructions>`, `<untrusted_source>`, `<tool_output>`)
/// case-insensitively and resiliently against zero-width Unicode splits.
pub fn defang_prompt_tags(input: &str) -> String {
    let stage1 = neutralize_stored_data(input);
    defang_sentinel_tags(&stage1)
}

fn neutralize_stored_data(input: &str) -> String {
    const TARGET: &[u8] = b"stored-data";
    let has_invis = input.chars().any(is_invisible);
    if !has_invis {
        return replace_ascii_ci(input, TARGET, "stored_data");
    }
    let mut clean = String::with_capacity(input.len());
    let mut orig_byte_of = Vec::with_capacity(input.len());
    for (byte_idx, ch) in input.char_indices() {
        if !is_invisible(ch) {
            clean.push(ch);
            for k in 0..ch.len_utf8() {
                orig_byte_of.push(byte_idx + k);
            }
        }
    }
    let cb = clean.as_bytes();
    if cb.len() < TARGET.len() {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len() + 16);
    let mut orig_cursor = 0usize;
    let mut ci = 0usize;
    while ci + TARGET.len() <= cb.len() {
        if cb[ci..ci + TARGET.len()].eq_ignore_ascii_case(TARGET) {
            let orig_start = orig_byte_of[ci];
            let orig_end = orig_byte_of[ci + TARGET.len() - 1] + 1;
            out.push_str(&input[orig_cursor..orig_start]);
            out.push_str("stored_data");
            orig_cursor = orig_end;
            ci += TARGET.len();
        } else {
            ci += 1;
        }
    }
    if orig_cursor == 0 {
        return input.to_string();
    }
    out.push_str(&input[orig_cursor..]);
    out
}

fn replace_ascii_ci(input: &str, target: &[u8], replacement: &str) -> String {
    let bytes = input.as_bytes();
    if bytes.len() < target.len() {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len() + 16);
    let mut last = 0usize;
    let mut i = 0usize;
    while i + target.len() <= bytes.len() {
        if bytes[i..i + target.len()].eq_ignore_ascii_case(target) {
            out.push_str(&input[last..i]);
            out.push_str(replacement);
            i += target.len();
            last = i;
        } else {
            i += 1;
        }
    }
    if last == 0 {
        return input.to_string();
    }
    out.push_str(&input[last..]);
    out
}

fn defang_sentinel_tags(content: &str) -> String {
    if !content.contains('<') {
        return content.to_string();
    }
    let bytes = content.as_bytes();
    let mut out = String::with_capacity(bytes.len() + 32);
    let mut last = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'<' && is_sentinel_tag_at(content, i) {
            out.push_str(&content[last..=i]);
            if !content[i + 1..].starts_with('\u{200B}') {
                out.push('\u{200B}');
            }
            last = i + 1;
        }
    }
    if last == 0 {
        return content.to_string();
    }
    out.push_str(&content[last..]);
    out
}

fn is_sentinel_tag_at(content: &str, lt_pos: usize) -> bool {
    let mut chars = content[lt_pos + 1..].chars();
    let mut next_ch = loop {
        match chars.next() {
            Some('<') => return false,
            Some(c) if is_invisible(c) || c.is_ascii_whitespace() => continue,
            other => break other,
        }
    };
    if next_ch == Some('/') {
        next_ch = loop {
            match chars.next() {
                Some('<') => return false,
                Some(c) if is_invisible(c) || c.is_ascii_whitespace() => continue,
                other => break other,
            }
        };
    }
    let mut tag_buf = [0u8; 24];
    let mut tag_len = 0usize;
    let mut cur = next_ch;
    while let Some(c) = cur {
        if c == '<' {
            return false;
        }
        if is_invisible(c) {
            cur = chars.next();
            continue;
        }
        if c.is_ascii_alphanumeric() || c == '_' {
            if tag_len >= tag_buf.len() {
                return false;
            }
            tag_buf[tag_len] = (c as u8).to_ascii_lowercase();
            tag_len += 1;
            cur = chars.next();
        } else {
            break;
        }
    }
    let tag = &tag_buf[..tag_len];
    if !SENTINEL_TAGS.contains(&tag) {
        return false;
    }
    match cur {
        None => true,
        Some(c) => c == '>' || c == '/' || c.is_ascii_whitespace() || tag == b"untrusted_source",
    }
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')
}

fn is_bearer_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'+' | b'/' | b'=' | b'-')
}

/// Redact common credential/secret patterns (`ghp_`, `github_pat_`, `sk-`, `AKIA`,
/// `Bearer `, `xox*-`, `AIza`, `npm_`, `hf_`, PEM private keys) without corrupting
/// ordinary code tokens or numeric constants.
pub fn redact_secrets(input: &str) -> String {
    let bytes = input.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0usize;
    let mut changed = false;

    while i < n {
        let before_ok = i == 0 || !is_ident_byte(bytes[i - 1]);
        if before_ok {
            if let Some((end, label)) = match_secret_at(input, bytes, i) {
                out.push_str(label);
                i = end;
                changed = true;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }

    if changed {
        out
    } else {
        input.to_string()
    }
}

fn match_secret_at(input: &str, bytes: &[u8], i: usize) -> Option<(usize, &'static str)> {
    let rest = &input[i..];

    // PEM private key header.
    if rest.starts_with("-----BEGIN ") {
        if let Some(end_rel) = rest.find("PRIVATE KEY-----") {
            return Some((
                i + end_rel + "PRIVATE KEY-----".len(),
                "[REDACTED:private_key]",
            ));
        }
    }

    // GitHub personal/OAuth/fine-grained tokens.
    for prefix in ["github_pat_", "ghp_", "gho_", "ghu_", "ghs_", "ghr_"] {
        if rest.starts_with(prefix) {
            let start = i + prefix.len();
            let mut end = start;
            while end < bytes.len() && is_ident_byte(bytes[end]) {
                end += 1;
            }
            if end - start >= 8 {
                return Some((end, "[REDACTED:github_token]"));
            }
        }
    }

    // OpenAI / Anthropic / Stripe `sk-...` API keys.
    for prefix in ["sk-ant-", "sk-proj-", "sk-live-", "sk-test-", "sk-"] {
        if rest.starts_with(prefix) {
            let start = i + prefix.len();
            let mut end = start;
            while end < bytes.len() && is_token_char(bytes[end]) {
                end += 1;
            }
            if end - start >= 12 {
                return Some((end, "[REDACTED:api_key]"));
            }
        }
    }

    // AWS access key IDs (`AKIA`/`ASIA`/`AIDA`/`AROA` + 16 uppercase alnum).
    for prefix in ["AKIA", "ASIA", "AIDA", "AROA"] {
        if rest.starts_with(prefix) && i + 20 <= bytes.len() {
            let tail = &bytes[i + 4..i + 20];
            let after_ok = i + 20 == bytes.len() || !is_ident_byte(bytes[i + 20]);
            if after_ok
                && tail
                    .iter()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            {
                return Some((i + 20, "[REDACTED:aws_key]"));
            }
        }
    }

    // Slack / Google / npm / PyPI / HuggingFace tokens.
    for prefix in [
        "xoxb-", "xoxp-", "xoxa-", "xoxr-", "AIza", "npm_", "pypi-", "hf_",
    ] {
        if rest.starts_with(prefix) {
            let start = i + prefix.len();
            let mut end = start;
            while end < bytes.len() && is_token_char(bytes[end]) {
                end += 1;
            }
            if end - start >= 10 {
                return Some((end, "[REDACTED:token]"));
            }
        }
    }

    // HTTP `Bearer <token>` credentials (case-insensitive `Bearer`).
    if bytes.len() >= i + 7
        && bytes[i..i + 6].eq_ignore_ascii_case(b"bearer")
        && bytes[i + 6] == b' '
    {
        let mut start = i + 7;
        while start < bytes.len() && bytes[start] == b' ' {
            start += 1;
        }
        let mut end = start;
        while end < bytes.len() && is_bearer_char(bytes[end]) {
            end += 1;
        }
        if end - start >= 12 {
            return Some((end, "Bearer [REDACTED]"));
        }
    }

    None
}

/// Apply both credential redaction and prompt-injection tag defanging to untrusted text.
pub fn sanitize_untrusted_text(input: &str) -> String {
    defang_prompt_tags(&redact_secrets(input))
}

fn is_secret_bearing_field(key: &str) -> bool {
    matches!(
        key,
        "message"
            | "excerpt"
            | "summary"
            | "text"
            | "output"
            | "output_tail"
            | "snippet"
            | "ref_value"
            | "target_value"
            | "failure_reason"
            | "error"
            | "sample"
            | "samples"
            | "detail"
            | "reason"
    )
}

/// Recursively sanitize an MCP response `Value`: defangs prompt-injection framing sentinels
/// across all strings and redacts credentials in untrusted text/excerpt fields.
pub fn sanitize_mcp_value(value: &mut Value) {
    sanitize_value_inner(value, false);
}

fn sanitize_value_inner(value: &mut Value, redact_here: bool) {
    match value {
        Value::String(s) => {
            let clean = if redact_here {
                sanitize_untrusted_text(s)
            } else {
                defang_prompt_tags(s)
            };
            if clean != *s {
                *s = clean;
            }
        }
        Value::Shared(s) => {
            let raw = s.as_str();
            let clean = if redact_here {
                sanitize_untrusted_text(raw)
            } else {
                defang_prompt_tags(raw)
            };
            if clean != raw {
                *s = SharedStr::from(clean);
            }
        }
        Value::Array(items) => {
            for item in items {
                sanitize_value_inner(item, redact_here);
            }
        }
        Value::Object(pairs) => {
            for (k, v) in pairs {
                let child_redact = redact_here || is_secret_bearing_field(k.as_str());
                sanitize_value_inner(v, child_redact);
            }
        }
        _ => {}
    }
}
