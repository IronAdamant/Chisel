//! Polyglot lexical comment/string stripping (Law G6) and syntax-tree facade.
//!
//! First principles: positive structural presence checks and constant extractors must
//! never be fooled by dead comments, docstrings, or inert string literals. This module
//! classifies every byte of source text into `Code`, `Comment`, `Docstring`, or `Str`
//! across Rust (raw strings `r#"..."#`, nested `/* /* */ */`), C/C++/JS/TS/JVM (`//`,
//! `/* */`, JS templates), Go (raw backtick strings), Python (`#`, `"""..."""`
//! docstrings), PowerShell (`<# ... #>`, `#`, backtick escapes), and `#`-comment scripts.

use crate::syntax_lex::{
    cpp_raw_string_end, is_cpp_digit_sep, is_python_docstring_start, js_regex_end, line_end,
    ps_double_end, ps_herestring_end, ps_single_end, quoted_end, raw_backtick_end, rust_char_end,
    rust_raw_end, triple_end,
};
pub use crate::syntax_tree::{parse, python_units, Node};

/// Lexical classification of each byte in a source file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Code,
    Comment,
    Docstring,
    Str,
}

/// Comment and string literal grammar family for polyglot stripping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolyglotSyntax {
    Rust,
    /// `//`, `/* */`, quotes, triple quotes, and backtick template literals (C/C++/JS/TS/JVM/C#).
    CLike,
    /// Like `CLike`, except backtick literals are raw (backslashes do not escape `` ` ``).
    Go,
    /// `#` comments, single/double quotes, and `"""..."""` / `'''...'''` docstrings/strings.
    Python,
    /// `<# ... #>` block comments, `#` line comments, `@"..."@` / `@'...'@`, backtick escapes.
    PowerShell,
    /// `#` comments (shell, YAML, TOML, Makefile, Ruby).
    Hash,
    /// Unknown/plain text: every byte is treated as `Zone::Code`.
    Plain,
}

/// Stripping mode for Law G6 positive presence checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StripMode {
    /// Strip comments, docstrings, and string literals (keep executable code tokens only).
    CodeOnly,
    /// Strip comments and docstrings, preserving string literals (e.g. CLI flag literals).
    CodeAndStrings,
}

impl StripMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CodeOnly => "code-only",
            Self::CodeAndStrings => "code-and-strings",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "code-only" | "code_only" => Ok(Self::CodeOnly),
            "code-and-strings" | "code_and_strings" => Ok(Self::CodeAndStrings),
            other => Err(format!(
                "invalid mode '{other}' (expected code-only or code-and-strings)"
            )),
        }
    }
}

/// Paired stripped and decoy-only views of a source file with exact 1-to-1 line alignment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StrippedSource {
    pub syntax: PolyglotSyntax,
    pub zones: Vec<Zone>,
    /// Kept bytes (stripped zones replaced with ASCII spaces; `\n` always preserved).
    pub kept: String,
    /// Stripped bytes only (kept zones replaced with ASCII spaces; `\n` always preserved).
    pub stripped_only: String,
}

/// Classify a repository-relative path into its `PolyglotSyntax`.
pub fn classify_syntax(path: &str) -> PolyglotSyntax {
    let norm = path.replace('\\', "/");
    let base = norm.rsplit('/').next().unwrap_or(&norm);
    let lower = base.to_ascii_lowercase();
    let ext = match lower.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext,
        _ => "",
    };
    match ext {
        "rs" => PolyglotSyntax::Rust,
        "py" | "pyi" | "pyw" => PolyglotSyntax::Python,
        "go" => PolyglotSyntax::Go,
        "ps1" | "psm1" | "psd1" => PolyglotSyntax::PowerShell,
        "c" | "h" | "hh" | "cc" | "cpp" | "cxx" | "hpp" | "hxx" | "inl" | "ipp" | "m" | "mm"
        | "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" | "java" | "kt" | "kts"
        | "scala" | "groovy" | "cs" | "swift" | "dart" | "php" => PolyglotSyntax::CLike,
        "sh" | "bash" | "zsh" | "ksh" | "fish" | "yml" | "yaml" | "mk" | "rb" | "toml" | "cfg"
        | "ini" | "conf" | "env" | "properties" => PolyglotSyntax::Hash,
        _ => {
            if matches!(lower.as_str(), "makefile" | "gnumakefile" | "justfile")
                || lower.starts_with("dockerfile")
                || norm.contains(".githooks/")
                || norm.contains(".husky/")
            {
                PolyglotSyntax::Hash
            } else {
                PolyglotSyntax::Plain
            }
        }
    }
}

/// Classify every byte of `text` into its lexical `Zone`.
pub fn lex_zones(text: &str, syntax: PolyglotSyntax) -> Vec<Zone> {
    let b = text.as_bytes();
    let n = b.len();
    let mut z = vec![Zone::Code; n];
    let mut i = 0;
    while i < n {
        let next = b.get(i + 1).copied();
        let (end, mark_zone) = match (syntax, b[i]) {
            (PolyglotSyntax::Plain, _) => break,
            (PolyglotSyntax::Rust | PolyglotSyntax::CLike | PolyglotSyntax::Go, b'/')
                if next == Some(b'/') =>
            {
                (line_end(b, i), Some(Zone::Comment))
            }
            (PolyglotSyntax::Rust, b'/') if next == Some(b'*') => {
                let (mut j, mut depth) = (i + 2, 1usize);
                while j < n && depth > 0 {
                    if b[j] == b'/' && b.get(j + 1) == Some(&b'*') {
                        depth += 1;
                        j += 2;
                    } else if b[j] == b'*' && b.get(j + 1) == Some(&b'/') {
                        depth -= 1;
                        j += 2;
                    } else {
                        j += 1;
                    }
                }
                (j, Some(Zone::Comment))
            }
            (PolyglotSyntax::CLike | PolyglotSyntax::Go, b'/') if next == Some(b'*') => {
                let end = text[i + 2..].find("*/").map(|p| i + 2 + p + 2).unwrap_or(n);
                (end, Some(Zone::Comment))
            }
            (PolyglotSyntax::CLike, b'/') => match js_regex_end(b, &z, i) {
                Some(end) => (end, Some(Zone::Str)),
                None => (i + 1, None),
            },
            (PolyglotSyntax::Rust, b'r' | b'b' | b'c') => match rust_raw_end(b, i) {
                Some(end) => (end, Some(Zone::Str)),
                None => (i + 1, None),
            },
            (PolyglotSyntax::Rust, b'"') => (quoted_end(b, i, b'"', false), Some(Zone::Str)),
            (PolyglotSyntax::Rust, b'\'') => match rust_char_end(b, i) {
                Some(end) => (end, Some(Zone::Str)),
                None => (i + 1, None),
            },
            (PolyglotSyntax::Python, q @ (b'"' | b'\''))
                if next == Some(q) && b.get(i + 2) == Some(&q) =>
            {
                let end = triple_end(b, i, q);
                let zone = if is_python_docstring_start(b, i) {
                    Zone::Docstring
                } else {
                    Zone::Str
                };
                (end, Some(zone))
            }
            (PolyglotSyntax::CLike, b'R') if next == Some(b'"') => match cpp_raw_string_end(b, i) {
                Some(end) => (end, Some(Zone::Str)),
                None => (i + 1, None),
            },
            (PolyglotSyntax::CLike, b'"') if next == Some(b'"') && b.get(i + 2) == Some(&b'"') => {
                (triple_end(b, i, b'"'), Some(Zone::Str))
            }
            (PolyglotSyntax::CLike, b'\'') if is_cpp_digit_sep(b, i) => (i + 1, None),
            (
                PolyglotSyntax::CLike
                | PolyglotSyntax::Go
                | PolyglotSyntax::Python
                | PolyglotSyntax::Hash,
                q @ (b'"' | b'\''),
            ) => (quoted_end(b, i, q, true), Some(Zone::Str)),
            (PolyglotSyntax::CLike, b'`') => (quoted_end(b, i, b'`', false), Some(Zone::Str)),
            (PolyglotSyntax::Go, b'`') => (raw_backtick_end(b, i), Some(Zone::Str)),
            (PolyglotSyntax::PowerShell, b'<') if next == Some(b'#') => {
                let end = text[i + 2..].find("#>").map(|p| i + 2 + p + 2).unwrap_or(n);
                (end, Some(Zone::Comment))
            }
            (PolyglotSyntax::PowerShell, b'@') if matches!(next, Some(b'"' | b'\'')) => {
                match ps_herestring_end(b, i, next.unwrap_or(b'"')) {
                    Some(end) => (end, Some(Zone::Str)),
                    None => (i + 1, None),
                }
            }
            (PolyglotSyntax::PowerShell, b'"') => (ps_double_end(b, i), Some(Zone::Str)),
            (PolyglotSyntax::PowerShell, b'\'') => (ps_single_end(b, i), Some(Zone::Str)),
            (PolyglotSyntax::PowerShell, b'#') => (line_end(b, i), Some(Zone::Comment)),
            (PolyglotSyntax::Python, b'#') => (line_end(b, i), Some(Zone::Comment)),
            (PolyglotSyntax::Hash, b'#')
                if i == 0
                    || b[i - 1].is_ascii_whitespace()
                    || matches!(b[i - 1], b';' | b'&' | b'|' | b'(' | b')') =>
            {
                (line_end(b, i), Some(Zone::Comment))
            }
            _ => (i + 1, None),
        };
        if let Some(zone) = mark_zone {
            for slot in &mut z[i.min(n)..end.min(n)] {
                *slot = zone;
            }
        }
        i = end.max(i + 1);
    }
    z
}

/// Strip comments/docstrings (and string literals in `CodeOnly` mode) from `text`,
/// returning line-aligned `kept` and `stripped_only` views.
pub fn strip_source(path: &str, text: &str, mode: StripMode) -> StrippedSource {
    let syntax = classify_syntax(path);
    let zones = lex_zones(text, syntax);
    let bytes = text.as_bytes();
    let mut kept = Vec::with_capacity(bytes.len());
    let mut stripped_only = Vec::with_capacity(bytes.len());
    for (&byte, &zone) in bytes.iter().zip(&zones) {
        if byte == b'\n' || byte == b'\r' {
            kept.push(byte);
            stripped_only.push(byte);
            continue;
        }
        let keep = match mode {
            StripMode::CodeOnly => zone == Zone::Code,
            StripMode::CodeAndStrings => matches!(zone, Zone::Code | Zone::Str),
        };
        if keep {
            kept.push(byte);
            stripped_only.push(b' ');
        } else {
            kept.push(b' ');
            stripped_only.push(byte);
        }
    }
    StrippedSource {
        syntax,
        zones,
        kept: String::from_utf8(kept).unwrap_or_default(),
        stripped_only: String::from_utf8(stripped_only).unwrap_or_default(),
    }
}
