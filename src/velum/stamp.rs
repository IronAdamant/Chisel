//! Canonical text and byte stamps built on `super::crypto` SHA-256.
//!
//! Schemes `sha256-c1` (canonical UTF-8 text) and `sha256` (exact bytes) are
//! frozen and match Sigillum's hashing contract byte-for-byte. This module
//! depends only on `std` and `super::crypto`, so tools that need only hashing
//! and stamps can embed just `crypto.rs` and `stamp.rs`.

use std::error::Error;
use std::fmt;

use super::crypto;

/// Compatibility facade matching `sigillum_core::sha256`.
pub mod sha256 {
    pub use super::crypto::Sha256;

    /// SHA-256 digest of `data`.
    pub fn digest(data: &[u8]) -> [u8; 32] {
        super::crypto::sha256(data)
    }

    /// Lowercase hex encoding of a 32-byte digest.
    pub fn hex(d: &[u8; 32]) -> String {
        super::crypto::hex_encode(d)
    }
}

/// A canonical form together with its hash function. The name is the prefix
/// of a stamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    /// SHA-256 of the c1 text canonical form.
    C1,
    /// SHA-256 of the bytes exactly as given.
    Raw,
}

impl Scheme {
    pub const ALL: [Scheme; 2] = [Scheme::C1, Scheme::Raw];

    pub fn name(self) -> &'static str {
        match self {
            Scheme::C1 => "sha256-c1",
            Scheme::Raw => "sha256",
        }
    }

    /// The short name used in arguments: `c1` or `raw`.
    pub fn short(self) -> &'static str {
        match self {
            Scheme::C1 => "c1",
            Scheme::Raw => "raw",
        }
    }

    /// The scheme a stamp prefix names. Exact: no aliases, no case folding.
    pub fn from_name(name: &str) -> Option<Scheme> {
        Scheme::ALL.into_iter().find(|s| s.name() == name)
    }

    /// The scheme an argument names: the full name or the short one.
    pub fn from_arg(arg: &str) -> Option<Scheme> {
        Scheme::ALL
            .into_iter()
            .find(|s| s.name() == arg || s.short() == arg)
    }
}

/// Content that has no canonical form under the scheme asked for.
#[derive(Debug, PartialEq, Eq)]
pub enum CanonError {
    /// Not valid UTF-8; `offset` is the first bad byte.
    NotUtf8 { offset: usize },
}

impl fmt::Display for CanonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CanonError::NotUtf8 { offset } => write!(
                f,
                "not valid UTF-8 (first bad byte at offset {offset}); hash binary content as raw bytes (scheme sha256)"
            ),
        }
    }
}

impl Error for CanonError {}

const BOM: &[u8] = b"\xEF\xBB\xBF";

/// The canonical bytes of `input` under `scheme`.
pub fn canonicalise(input: &[u8], scheme: Scheme) -> Result<Vec<u8>, CanonError> {
    match scheme {
        Scheme::Raw => Ok(input.to_vec()),
        Scheme::C1 => c1(input),
    }
}

fn c1(input: &[u8]) -> Result<Vec<u8>, CanonError> {
    if let Err(e) = std::str::from_utf8(input) {
        return Err(CanonError::NotUtf8 {
            offset: e.valid_up_to(),
        });
    }
    let mut body = input;
    while let Some(after) = body.strip_prefix(BOM) {
        body = after;
    }
    let mut out = Vec::with_capacity(body.len() + 1);
    // Length of `out` after the last line that had content once trimmed.
    let mut keep = 0;
    let mut rest = body;
    loop {
        let end = rest
            .iter()
            .position(|b| *b == b'\n' || *b == b'\r')
            .unwrap_or(rest.len());
        let mut line = &rest[..end];
        while let [head @ .., b' ' | b'\t'] = line {
            line = head;
        }
        out.extend_from_slice(line);
        if !line.is_empty() {
            keep = out.len();
        }
        if end == rest.len() {
            break;
        }
        let step = if rest[end] == b'\r' && rest.get(end + 1) == Some(&b'\n') {
            2
        } else {
            1
        };
        out.push(b'\n');
        rest = &rest[end + step..];
    }
    out.truncate(keep);
    if !out.is_empty() {
        out.push(b'\n');
    }
    Ok(out)
}

/// A digest together with the canonical form it was made under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub scheme: Scheme,
    pub digest: [u8; 32],
}

impl fmt::Display for Stamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}",
            self.scheme.name(),
            crypto::hex_encode(&self.digest)
        )
    }
}

/// A stamp that could not be read.
#[derive(Debug, PartialEq, Eq)]
pub struct StampError(pub String);

impl fmt::Display for StampError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for StampError {}

impl Stamp {
    /// Read a stamp written as `<scheme>:<hex>`. The hex must be 64 digits;
    /// upper case is accepted and read as lower case. An unknown scheme is an
    /// error, never a mismatch: it means a newer canonical form, not drift.
    pub fn parse(text: &str) -> Result<Stamp, StampError> {
        let preview = |s: &str| -> String {
            const CAP: usize = 128;
            if s.len() <= CAP {
                return s.to_string();
            }
            let mut end = CAP;
            while end > 0 && !s.is_char_boundary(end) {
                end -= 1;
            }
            format!("{}...", &s[..end])
        };
        let Some((name, hex)) = text.trim().split_once(':') else {
            return Err(StampError(format!(
                "not a stamp: {:?} (expected <scheme>:<64 hex>, for example sha256-c1:...)",
                preview(text)
            )));
        };
        let Some(scheme) = Scheme::from_name(name) else {
            let known: Vec<&str> = Scheme::ALL.iter().map(|s| s.name()).collect();
            return Err(StampError(format!(
                "unknown scheme {:?}; this build knows {}. A newer version may have written it",
                preview(name),
                known.join(", ")
            )));
        };
        Ok(Stamp {
            scheme,
            digest: parse_hex(hex)?,
        })
    }

    /// Like [`Stamp::parse`], but bare 64-digit hex (no scheme) is read under
    /// `bare`. For interop with plain `sha256sum` output (`sha256`).
    pub fn parse_or_bare(text: &str, bare: Scheme) -> Result<Stamp, StampError> {
        let t = text.trim();
        if !t.contains(':') {
            return Ok(Stamp {
                scheme: bare,
                digest: parse_hex(t)?,
            });
        }
        Stamp::parse(t)
    }
}

fn parse_hex(hex: &str) -> Result<[u8; 32], StampError> {
    let bytes = hex.as_bytes();
    if bytes.len() != 64 {
        return Err(StampError(format!(
            "digest must be 64 hex digits, got {}",
            bytes.len()
        )));
    }
    let decoded = crypto::hex_decode(hex)
        .ok_or_else(|| StampError("digest must be hex digits 0-9 and a-f".into()))?;
    let mut out = [0u8; 32];
    out.copy_from_slice(&decoded);
    Ok(out)
}

/// Canonicalise `content` under `scheme`, then SHA-256 it.
pub fn hash(content: &[u8], scheme: Scheme) -> Result<Stamp, CanonError> {
    let bytes = canonicalise(content, scheme)?;
    Ok(Stamp {
        scheme,
        digest: crypto::sha256(&bytes),
    })
}

/// The outcome of a check: `actual` is the stamp the content has now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub matches: bool,
    pub actual: Stamp,
}

/// Re-hash `content` under the expected stamp's scheme and compare.
pub fn verify(content: &[u8], expected: &Stamp) -> Result<Verdict, CanonError> {
    let actual = hash(content, expected.scheme)?;
    Ok(Verdict {
        matches: actual.digest == expected.digest,
        actual,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(s: &[u8]) -> Vec<u8> {
        canonicalise(s, Scheme::C1).unwrap()
    }

    #[test]
    fn line_endings() {
        assert_eq!(c(b"a\r\nb\rc\n"), b"a\nb\nc\n");
        assert_eq!(c(b"a\r\r\nb"), b"a\n\nb\n");
        assert_eq!(c(b"a\n\r"), b"a\n");
    }

    #[test]
    fn whitespace_and_trailing_lines() {
        assert_eq!(c(b"a \t\n\t b\t\n\n \n"), b"a\n\t b\n");
        assert_eq!(c(b"\n\na\n\n\nb"), b"\n\na\n\n\nb\n");
        assert_eq!(c(b""), b"");
        assert_eq!(c(b" \r\n\t\n"), b"");
        assert_eq!(c("a\u{a0}".as_bytes()), "a\u{a0}\n".as_bytes());
    }

    #[test]
    fn leading_boms() {
        assert_eq!(c(b"\xEF\xBB\xBFa"), b"a\n");
        assert_eq!(c(b"\xEF\xBB\xBF\xEF\xBB\xBFa"), b"a\n");
        assert_eq!(c(b"a\xEF\xBB\xBF"), b"a\xEF\xBB\xBF\n");
    }

    #[test]
    fn idempotent() {
        for s in [
            &b"x \r\n\r\ny\t"[..],
            b"",
            b"\n",
            b"q",
            b"\xEF\xBB\xBF \n",
            b"\xEF\xBB\xBF\xEF\xBB\xBFz",
        ] {
            let once = c(s);
            assert_eq!(c(&once), once);
        }
    }

    #[test]
    fn bad_utf8() {
        assert_eq!(
            canonicalise(b"ab\xFFc", Scheme::C1),
            Err(CanonError::NotUtf8 { offset: 2 })
        );
        assert_eq!(canonicalise(b"ab\xFF", Scheme::Raw).unwrap(), b"ab\xFF");
    }
}
