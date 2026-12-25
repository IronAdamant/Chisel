//! Bounded MCP JSON-RPC 2.0 stdio framing (newline-delimited and LSP `Content-Length`)
//! and iterative top-level primitive `"id"` extraction for oversized frames (`MR2-S-9`, `MR2-L-11`).
//!
//! First principles:
//! - Both newline-delimited and `Content-Length` frames enforce a `4 MiB` ceiling (`MAX_BODY_BYTES`),
//!   matching `Velum` and `Mem-Harness`.
//! - Oversized newline lines and oversized `Content-Length` bodies up to `MAX_SKIP_BODY_BYTES`
//!   (`16 MiB`) retain an `8 KiB` prefix while draining so top-level primitive `"id"` (`String` or
//!   finite `Number`) is echoed in the `-32600` error reply and the session stays alive.
//! - Above `MAX_SKIP_BODY_BYTES`, return a fatal `-32600` immediately without reading the body so
//!   a hostile `Content-Length` header cannot DoS-hang the server.

use crate::json::Value;
use crate::velum::json::JsonValue;
use std::io::{self, BufRead, Read, Write};
use std::num::IntErrorKind;

/// Hard per-frame byte ceiling for JSON-RPC 2.0 messages (4 MiB).
pub const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;

/// Maximum oversized `Content-Length` body drained to keep a session alive (16 MiB).
pub const MAX_SKIP_BODY_BYTES: usize = 16 * 1024 * 1024;

/// Prefix bytes retained while draining an oversized frame to extract top-level `"id"` (8 KiB).
pub const OVERSIZED_ID_PREFIX_BYTES: usize = 8 * 1024;

const MAX_HEADER_BYTES: usize = 64 * 1024;

pub(crate) enum FrameError {
    /// Exceeded `MAX_BODY_BYTES`. When `fatal` is true, emit `-32600` and terminate the loop.
    Oversized {
        id: Value,
        newline: bool,
        message: String,
        fatal: bool,
    },
    /// Recoverable decode error (invalid UTF-8 payload): emit `-32700` and continue.
    Parse { newline: bool, message: String },
    /// Fatal header/stream error: emit `-32700` and terminate to prevent request smuggling.
    Fatal {
        newline: bool,
        message: String,
        kind: io::ErrorKind,
    },
}

fn fatal_cl(kind: io::ErrorKind, msg: impl Into<String>) -> FrameError {
    FrameError::Fatal {
        newline: false,
        message: msg.into(),
        kind,
    }
}

fn fatal_in(msg: &str) -> FrameError {
    fatal_cl(io::ErrorKind::InvalidInput, msg)
}

fn oversized(id: Value, newline: bool, msg: impl Into<String>, fatal: bool) -> FrameError {
    FrameError::Oversized {
        id,
        newline,
        message: msg.into(),
        fatal,
    }
}

enum RawLine {
    Eof,
    Line(Vec<u8>),
    TooLong(Vec<u8>),
}

/// Exact-byte `BufRead` adapter over `&mut impl Read` so `read_message` never over-reads past
/// a frame boundary while sharing `read_incoming` with buffered stdio (`StdinLock`).
struct SingleByteBufRead<'a, R: Read> {
    inner: &'a mut R,
    byte: [u8; 1],
    filled: bool,
}

impl<R: Read> Read for SingleByteBufRead<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.filled {
            if buf.is_empty() {
                return Ok(0);
            }
            buf[0] = self.byte[0];
            self.filled = false;
            return Ok(1);
        }
        self.inner.read(buf)
    }
}

impl<R: Read> BufRead for SingleByteBufRead<'_, R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if !self.filled {
            self.filled = self.inner.read(&mut self.byte)? > 0;
        }
        Ok(if self.filled { &self.byte[..] } else { &[] })
    }

    fn consume(&mut self, amt: usize) {
        if amt > 0 {
            self.filled = false;
        }
    }
}

fn retain_oversized_prefix(buf: &mut Vec<u8>, extra: &[u8]) {
    let mut prefix = Vec::with_capacity(OVERSIZED_ID_PREFIX_BYTES);
    prefix.extend_from_slice(&buf[..buf.len().min(OVERSIZED_ID_PREFIX_BYTES)]);
    if prefix.len() < OVERSIZED_ID_PREFIX_BYTES {
        let need = OVERSIZED_ID_PREFIX_BYTES - prefix.len();
        prefix.extend_from_slice(&extra[..extra.len().min(need)]);
    }
    *buf = prefix;
}

fn read_raw_line_bounded<R: BufRead>(input: &mut R, max_len: usize) -> io::Result<RawLine> {
    let mut buf = Vec::new();
    let mut overflowed = false;
    loop {
        let available = input.fill_buf()?;
        if available.is_empty() {
            if buf.is_empty() && !overflowed {
                return Ok(RawLine::Eof);
            }
            if overflowed || buf.len() > max_len {
                buf.truncate(OVERSIZED_ID_PREFIX_BYTES);
                return Ok(RawLine::TooLong(buf));
            }
            return Ok(RawLine::Line(buf));
        }
        if let Some(nl_pos) = available.iter().position(|&b| b == b'\n') {
            let content = &available[..nl_pos];
            if !overflowed {
                let has_cr = content.last() == Some(&b'\r')
                    || (content.is_empty() && buf.last() == Some(&b'\r'));
                if buf.len() + content.len() - usize::from(has_cr) > max_len {
                    overflowed = true;
                    retain_oversized_prefix(&mut buf, content);
                } else {
                    buf.extend_from_slice(content);
                    if has_cr {
                        buf.pop();
                    }
                }
            }
            input.consume(nl_pos + 1);
            return Ok(if overflowed {
                RawLine::TooLong(buf)
            } else {
                RawLine::Line(buf)
            });
        }
        let take = available.len();
        if !overflowed {
            if buf.len() + take > max_len + 1 {
                overflowed = true;
                retain_oversized_prefix(&mut buf, available);
            } else {
                buf.extend_from_slice(available);
            }
        }
        input.consume(take);
    }
}

enum DrainOutcome {
    Complete(Vec<u8>),
    EarlyEof(Vec<u8>),
    Io(io::Error),
}

fn drain_bytes_with_prefix<R: Read>(input: &mut R, mut left: usize) -> DrainOutcome {
    let mut prefix = Vec::with_capacity(left.min(OVERSIZED_ID_PREFIX_BYTES));
    let mut buf = [0u8; 8192];
    while left > 0 {
        let take = left.min(buf.len());
        let n = match input.read(&mut buf[..take]) {
            Ok(0) => return DrainOutcome::EarlyEof(prefix),
            Ok(n) => n,
            Err(e) => return DrainOutcome::Io(e),
        };
        if prefix.len() < OVERSIZED_ID_PREFIX_BYTES {
            let need = OVERSIZED_ID_PREFIX_BYTES - prefix.len();
            prefix.extend_from_slice(&buf[..n.min(need)]);
        }
        left -= n;
    }
    DrainOutcome::Complete(prefix)
}

fn parse_strict_content_length(raw: &str) -> Result<usize, FrameError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(fatal_in("invalid Content-Length header"));
    }
    match trimmed.parse::<usize>() {
        Ok(n) => Ok(n),
        Err(e) if *e.kind() == IntErrorKind::PosOverflow => Ok(usize::MAX),
        Err(_) => Err(fatal_in("invalid Content-Length header")),
    }
}

pub(crate) fn read_incoming<R: BufRead>(
    input: &mut R,
) -> Result<Option<(String, bool)>, FrameError> {
    let first_line = loop {
        match read_raw_line_bounded(input, MAX_BODY_BYTES) {
            Ok(RawLine::Eof) => return Ok(None),
            Ok(RawLine::TooLong(prefix)) => {
                let id = extract_oversized_id(&prefix).unwrap_or(Value::Null);
                return Err(oversized(
                    id,
                    true,
                    format!("request exceeds maximum size of {MAX_BODY_BYTES} bytes"),
                    false,
                ));
            }
            Ok(RawLine::Line(raw)) if raw.iter().all(u8::is_ascii_whitespace) => continue,
            Ok(RawLine::Line(raw)) => break raw,
            Err(e) => {
                return Err(FrameError::Fatal {
                    newline: true,
                    message: e.to_string(),
                    kind: e.kind(),
                });
            }
        }
    };

    let Ok(first_text) = std::str::from_utf8(&first_line) else {
        return Err(FrameError::Parse {
            newline: true,
            message: "invalid UTF-8 in JSON-RPC frame".into(),
        });
    };
    let trimmed = first_text.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("content-length:") && !lower.starts_with("content-type:") {
        return Ok(Some((trimmed.to_string(), true)));
    }

    let mut len = match lower.strip_prefix("content-length:") {
        Some(v) => Some(parse_strict_content_length(v)?),
        None => None,
    };
    let mut header_bytes = first_line.len();
    let mut saw_blank = false;
    loop {
        let raw = match read_raw_line_bounded(input, MAX_HEADER_BYTES) {
            Ok(RawLine::Eof) => break,
            Ok(RawLine::TooLong(_)) => return Err(fatal_in("header too large")),
            Ok(RawLine::Line(raw)) => raw,
            Err(e) => return Err(fatal_cl(e.kind(), e.to_string())),
        };
        if raw.is_empty() {
            saw_blank = true;
            break;
        }
        header_bytes += raw.len();
        if header_bytes > MAX_HEADER_BYTES {
            return Err(fatal_in("header too large"));
        }
        let line = std::str::from_utf8(&raw)
            .map_err(|_| fatal_in("invalid UTF-8 in Content-Length header"))?;
        if let Some(v) = line
            .trim()
            .to_ascii_lowercase()
            .strip_prefix("content-length:")
        {
            if len.is_some() {
                return Err(fatal_in("duplicate Content-Length header"));
            }
            len = Some(parse_strict_content_length(v)?);
        }
    }
    if !saw_blank {
        return Err(fatal_cl(
            io::ErrorKind::UnexpectedEof,
            "unterminated Content-Length headers",
        ));
    }
    let len = len.ok_or_else(|| fatal_in("missing Content-Length header"))?;

    if len > MAX_SKIP_BODY_BYTES {
        return Err(oversized(
            Value::Null,
            false,
            format!(
                "request Content-Length {len} exceeds maximum skippable size of {MAX_SKIP_BODY_BYTES} bytes"
            ),
            true,
        ));
    }
    if len > MAX_BODY_BYTES {
        return match drain_bytes_with_prefix(input, len) {
            DrainOutcome::Complete(prefix) => Err(oversized(
                extract_oversized_id(&prefix).unwrap_or(Value::Null),
                false,
                format!("request exceeds maximum size of {MAX_BODY_BYTES} bytes"),
                false,
            )),
            DrainOutcome::EarlyEof(prefix) => Err(oversized(
                extract_oversized_id(&prefix).unwrap_or(Value::Null),
                false,
                "oversized Content-Length body ended early",
                true,
            )),
            DrainOutcome::Io(e) => Err(fatal_cl(e.kind(), e.to_string())),
        };
    }

    let mut body = vec![0u8; len];
    if len > 0 {
        input
            .read_exact(&mut body)
            .map_err(|e| fatal_cl(e.kind(), e.to_string()))?;
    }
    let text = String::from_utf8(body).map_err(|_| FrameError::Parse {
        newline: false,
        message: "invalid UTF-8 in Content-Length body".into(),
    })?;
    Ok(Some((text, false)))
}

pub fn read_message(input: &mut impl Read) -> io::Result<Option<String>> {
    let mut adapter = SingleByteBufRead {
        inner: input,
        byte: [0u8; 1],
        filled: false,
    };
    match read_incoming(&mut adapter) {
        Ok(opt) => Ok(opt.map(|(body, _)| body)),
        Err(FrameError::Oversized { message, fatal, .. }) => Err(io::Error::new(
            if fatal {
                io::ErrorKind::InvalidInput
            } else {
                io::ErrorKind::InvalidData
            },
            message,
        )),
        Err(FrameError::Parse { message, .. }) => {
            Err(io::Error::new(io::ErrorKind::InvalidData, message))
        }
        Err(FrameError::Fatal { message, kind, .. }) => Err(io::Error::new(kind, message)),
    }
}

pub fn write_message(output: &mut impl Write, body: &str, newline: bool) -> io::Result<()> {
    if newline {
        writeln!(output, "{body}")?;
    } else {
        write!(output, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
    }
    output.flush()
}

fn skip_json_ws(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() && matches!(bytes[*pos], b' ' | b'\t' | b'\r' | b'\n') {
        *pos += 1;
    }
}

fn scan_json_string(bytes: &[u8], pos: &mut usize) -> bool {
    if bytes.get(*pos) != Some(&b'"') {
        return false;
    }
    *pos += 1;
    while *pos < bytes.len() {
        match bytes[*pos] {
            b'\\' => {
                *pos += 2;
                if *pos > bytes.len() {
                    *pos = bytes.len();
                    return false;
                }
            }
            b'"' => {
                *pos += 1;
                return true;
            }
            _ => *pos += 1,
        }
    }
    false
}

fn skip_json_value(bytes: &[u8], pos: &mut usize) -> bool {
    match bytes.get(*pos) {
        None => false,
        Some(b'"') => scan_json_string(bytes, pos),
        Some(b'{' | b'[') => {
            let mut depth = 1usize;
            *pos += 1;
            while *pos < bytes.len() && depth > 0 {
                match bytes[*pos] {
                    b'"' if !scan_json_string(bytes, pos) => return false,
                    b'"' => {}
                    b'{' | b'[' => {
                        depth += 1;
                        *pos += 1;
                    }
                    b'}' | b']' => {
                        depth -= 1;
                        *pos += 1;
                    }
                    _ => *pos += 1,
                }
            }
            depth == 0
        }
        Some(_) => {
            while *pos < bytes.len()
                && !matches!(
                    bytes[*pos],
                    b' ' | b'\t' | b'\r' | b'\n' | b',' | b'}' | b']'
                )
            {
                *pos += 1;
            }
            *pos < bytes.len()
        }
    }
}

/// Extract a top-level primitive `"id"` (`String` or finite `Number`; never object, array,
/// boolean, `null`, nested `"id"`, or truncated literal) from an oversized frame prefix.
pub fn extract_oversized_id(prefix: &[u8]) -> Option<Value> {
    let bounded = &prefix[..prefix.len().min(OVERSIZED_ID_PREFIX_BYTES)];
    let text = match std::str::from_utf8(bounded) {
        Ok(s) => s,
        Err(e) => std::str::from_utf8(&bounded[..e.valid_up_to()]).ok()?,
    };
    let bytes = text.as_bytes();
    let mut pos = 0usize;
    skip_json_ws(bytes, &mut pos);
    if bytes.get(pos) != Some(&b'{') {
        return None;
    }
    pos += 1;

    let mut found: Option<Value> = None;
    loop {
        skip_json_ws(bytes, &mut pos);
        if bytes.get(pos) != Some(&b'"') {
            break;
        }
        let key_start = pos;
        if !scan_json_string(bytes, &mut pos) {
            break;
        }
        let Ok(JsonValue::Str(key)) = text
            .get(key_start..pos)
            .map_or(Err(()), |s| JsonValue::parse(s).map_err(|_| ()))
        else {
            break;
        };
        skip_json_ws(bytes, &mut pos);
        if bytes.get(pos) != Some(&b':') {
            break;
        }
        pos += 1;
        skip_json_ws(bytes, &mut pos);
        if pos >= bytes.len() {
            break;
        }

        if key == "id" {
            match bytes[pos] {
                b'"' => {
                    let v_start = pos;
                    if !scan_json_string(bytes, &mut pos) {
                        found = None;
                        break;
                    }
                    match text
                        .get(v_start..pos)
                        .and_then(|s| JsonValue::parse(s).ok())
                    {
                        Some(JsonValue::Str(s)) => found = Some(Value::String(s)),
                        _ => {
                            found = None;
                            break;
                        }
                    }
                }
                b'-' | b'0'..=b'9' => {
                    let v_start = pos;
                    while pos < bytes.len()
                        && matches!(bytes[pos], b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')
                    {
                        pos += 1;
                    }
                    if !matches!(
                        bytes.get(pos),
                        Some(b' ' | b'\t' | b'\r' | b'\n' | b',' | b'}')
                    ) {
                        found = None;
                        break;
                    }
                    match text
                        .get(v_start..pos)
                        .and_then(|s| JsonValue::parse(s).ok())
                    {
                        Some(JsonValue::Int(n)) => found = Some(Value::Int(n)),
                        Some(JsonValue::Float(f)) if f.is_finite() => found = Some(Value::Float(f)),
                        _ => {
                            found = None;
                            break;
                        }
                    }
                }
                _ => {
                    found = None;
                    if !skip_json_value(bytes, &mut pos) {
                        break;
                    }
                }
            }
        } else if !skip_json_value(bytes, &mut pos) {
            break;
        }

        skip_json_ws(bytes, &mut pos);
        if bytes.get(pos) == Some(&b',') {
            pos += 1;
        } else {
            break;
        }
    }
    found
}
