//! Syntax classification and lexical zone scanner (code, comment, string literal)
//! used by the diff suppression guard so markers inside strings or docs are ignored.

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Zone {
    Code,
    Comment,
    Str,
}

/// How a file's comments and strings are written.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Syntax {
    Rust,
    /// `//`, `/* */`, quotes and backtick template literals: JS, TS, Java, Kotlin, C, C++, etc.
    CLike,
    /// Like `CLike`, except backtick strings are raw (backslashes do not escape `` ` ``).
    Go,
    Python,
    /// `#` comments: shell, YAML, TOML, Makefile, Ruby.
    Hash,
    /// No comment syntax known: every byte is content.
    Plain,
}

/// Which markers a file can hold.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Family {
    Rust,
    Python,
    Js,
    Go,
    Jvm,
    C,
    /// A shell script, a CI file, a Makefile, `package.json`: where a command line lives.
    Script,
    Other,
    /// Markdown and plain text: nothing in a document switches a check off.
    Prose,
}

pub(super) fn classify(path: &str) -> (Syntax, Family) {
    let path = path.replace('\\', "/");
    let base = path.rsplit('/').next().unwrap_or(&path);
    let lower = base.to_ascii_lowercase();
    let ext = match lower.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext,
        _ => "",
    };
    match ext {
        "rs" => return (Syntax::Rust, Family::Rust),
        "py" | "pyi" | "pyw" => return (Syntax::Python, Family::Python),
        "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" => {
            return (Syntax::CLike, Family::Js)
        }
        "go" => return (Syntax::Go, Family::Go),
        "java" | "kt" | "kts" | "scala" | "groovy" => return (Syntax::CLike, Family::Jvm),
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hxx" | "m" | "mm" => {
            return (Syntax::CLike, Family::C)
        }
        "cs" | "swift" | "dart" | "php" => return (Syntax::CLike, Family::Other),
        "sh" | "bash" | "zsh" | "ksh" | "fish" | "ps1" | "psm1" | "yml" | "yaml" | "mk" => {
            return (Syntax::Hash, Family::Script)
        }
        "bat" | "cmd" => return (Syntax::Plain, Family::Script),
        "md" | "markdown" | "mdx" | "txt" | "rst" | "adoc" => {
            return (Syntax::Plain, Family::Prose)
        }
        "rb" | "toml" | "cfg" | "ini" | "conf" | "env" | "properties" => {
            return (Syntax::Hash, Family::Other)
        }
        _ => {}
    }
    if lower == "package.json" {
        return (Syntax::Plain, Family::Script);
    }
    if matches!(lower.as_str(), "makefile" | "gnumakefile" | "justfile")
        || lower.starts_with("dockerfile")
        || path.contains(".githooks/")
        || path.contains(".husky/")
    {
        return (Syntax::Hash, Family::Script);
    }
    if matches!(
        lower.as_str(),
        "readme" | "changelog" | "license" | "notice" | "authors"
    ) {
        return (Syntax::Plain, Family::Prose);
    }
    (Syntax::Plain, Family::Other)
}

pub(super) fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn line_end(b: &[u8], from: usize) -> usize {
    b[from..]
        .iter()
        .position(|c| *c == b'\n')
        .map(|p| from + p)
        .unwrap_or(b.len())
}

/// A quoted run starting at `open`, ended by `quote` (a backslash escapes the next byte). With
/// `one_line` it also ends at the end of the line. Returns the index past it.
fn quoted_end(b: &[u8], open: usize, quote: u8, one_line: bool) -> usize {
    let mut j = open + 1;
    while j < b.len() {
        match b[j] {
            b'\\' => j += 2,
            b'\n' if one_line => return j,
            c if c == quote => return j + 1,
            _ => j += 1,
        }
    }
    b.len()
}

/// The index past a Go raw string literal starting at the opening backtick `open`.
/// Backslashes have no special meaning inside Go raw strings.
fn raw_backtick_end(b: &[u8], open: usize) -> usize {
    b[open + 1..]
        .iter()
        .position(|c| *c == b'`')
        .map(|p| open + 1 + p + 1)
        .unwrap_or(b.len())
}

/// The index past a run that starts at `open` and ends with the three bytes `quote`.
fn triple_end(b: &[u8], open: usize, quote: u8) -> usize {
    let mut j = open + 3;
    while j < b.len() {
        if b[j] == b'\\' {
            j += 2;
        } else if b[j] == quote && b.get(j + 1) == Some(&quote) && b.get(j + 2) == Some(&quote) {
            return j + 3;
        } else {
            j += 1;
        }
    }
    b.len()
}

/// A Rust raw string (`r"..."`, `r#"..."#`, with a `b` or `c` in front) starting at `i`.
fn rust_raw_end(b: &[u8], i: usize) -> Option<usize> {
    if i > 0 && is_ident(b[i - 1]) {
        return None;
    }
    let mut j = i;
    if matches!(b.get(j), Some(b'b' | b'c')) {
        j += 1;
    }
    if b.get(j) != Some(&b'r') {
        return None;
    }
    j += 1;
    let hashes = b[j..].iter().take_while(|c| **c == b'#').count();
    j += hashes;
    if b.get(j) != Some(&b'"') {
        return None;
    }
    j += 1;
    while j < b.len() {
        if b[j] == b'"' && b[j + 1..].iter().take_while(|c| **c == b'#').count() >= hashes {
            return Some(j + 1 + hashes);
        }
        j += 1;
    }
    Some(b.len())
}

/// A Rust char literal starting at the quote `i` (`'a'`, `'\n'`, `'"'`). Lifetimes are `None`.
fn rust_char_end(b: &[u8], i: usize) -> Option<usize> {
    match b.get(i + 1)? {
        b'\\' => {
            let close = b[i + 2..].iter().take(10).position(|c| *c == b'\'')?;
            Some(i + 2 + close + 1)
        }
        first => {
            let len = match first {
                0x00..=0x7f => 1,
                0xc0..=0xdf => 2,
                0xe0..=0xef => 3,
                _ => 4,
            };
            (b.get(i + 1 + len) == Some(&b'\'')).then_some(i + 2 + len)
        }
    }
}

/// For every byte of `text`: code, comment or string literal.
fn zones(text: &str, syntax: Syntax) -> Vec<Zone> {
    let b = text.as_bytes();
    let n = b.len();
    let mut z = vec![Zone::Code; n];
    let mut fill = |from: usize, to: usize, zone: Zone| {
        for slot in &mut z[from.min(n)..to.min(n)] {
            *slot = zone;
        }
    };
    let mut i = 0;
    while i < n {
        let next = b.get(i + 1).copied();
        let end = match (syntax, b[i]) {
            (Syntax::Plain, _) => break,
            (Syntax::Rust | Syntax::CLike | Syntax::Go, b'/') if next == Some(b'/') => {
                let end = line_end(b, i);
                fill(i, end, Zone::Comment);
                end
            }
            (Syntax::Rust, b'/') if next == Some(b'*') => {
                let (mut j, mut depth) = (i + 2, 1);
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
                fill(i, j, Zone::Comment);
                j
            }
            (Syntax::CLike | Syntax::Go, b'/') if next == Some(b'*') => {
                let end = text[i + 2..].find("*/").map(|p| i + 2 + p + 2).unwrap_or(n);
                fill(i, end, Zone::Comment);
                end
            }
            (Syntax::Rust, b'r' | b'b' | b'c') => match rust_raw_end(b, i) {
                Some(end) => {
                    fill(i, end, Zone::Str);
                    end
                }
                None => i + 1,
            },
            (Syntax::Rust, b'"') => {
                let end = quoted_end(b, i, b'"', false);
                fill(i, end, Zone::Str);
                end
            }
            (Syntax::Rust, b'\'') => match rust_char_end(b, i) {
                Some(end) => {
                    fill(i, end, Zone::Str);
                    end
                }
                None => i + 1,
            },
            (Syntax::CLike | Syntax::Python, q @ (b'"' | b'\''))
                if next == Some(q)
                    && b.get(i + 2) == Some(&q)
                    && (syntax == Syntax::Python || q == b'"') =>
            {
                let end = triple_end(b, i, q);
                fill(i, end, Zone::Str);
                end
            }
            (Syntax::CLike | Syntax::Go | Syntax::Python | Syntax::Hash, q @ (b'"' | b'\'')) => {
                let end = quoted_end(b, i, q, true);
                fill(i, end, Zone::Str);
                end
            }
            (Syntax::CLike, b'`') => {
                let end = quoted_end(b, i, b'`', false);
                fill(i, end, Zone::Str);
                end
            }
            (Syntax::Go, b'`') => {
                let end = raw_backtick_end(b, i);
                fill(i, end, Zone::Str);
                end
            }
            (Syntax::Python, b'#') => {
                let end = line_end(b, i);
                fill(i, end, Zone::Comment);
                end
            }
            (Syntax::Hash, b'#') if i == 0 || b[i - 1].is_ascii_whitespace() => {
                let end = line_end(b, i);
                fill(i, end, Zone::Comment);
                end
            }
            _ => i + 1,
        };
        i = end.max(i + 1);
    }
    z
}

/// A text with its zones and line starts.
pub(super) struct Lexed<'a> {
    pub(super) text: &'a str,
    zones: Vec<Zone>,
    starts: Vec<usize>,
}

impl<'a> Lexed<'a> {
    pub(super) fn new(text: &'a str, syntax: Syntax) -> Self {
        let mut starts = vec![0];
        starts.extend(
            text.bytes()
                .enumerate()
                .filter(|(_, c)| *c == b'\n')
                .map(|(i, _)| i + 1),
        );
        Lexed {
            text,
            zones: zones(text, syntax),
            starts,
        }
    }

    pub(super) fn line_count(&self) -> usize {
        self.starts.len()
    }

    pub(super) fn line_span(&self, line: usize) -> (usize, usize) {
        let from = self.starts[line];
        let to = self
            .starts
            .get(line + 1)
            .map(|s| s - 1)
            .unwrap_or(self.text.len());
        (from, to.max(from))
    }

    pub(super) fn line(&self, line: usize) -> &'a str {
        let (from, to) = self.line_span(line);
        self.text[from..to].trim_end_matches('\r')
    }

    pub(super) fn zone(&self, at: usize) -> Zone {
        self.zones.get(at).copied().unwrap_or(Zone::Code)
    }

    /// 0-based line index containing byte offset `at`.
    pub(super) fn line_of_offset(&self, at: usize) -> usize {
        match self.starts.binary_search(&at) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        }
    }
}

/// Advance past ASCII whitespace and comment zones starting at `at`.
pub(super) fn skip_trivia(lx: &Lexed<'_>, mut at: usize) -> usize {
    let b = lx.text.as_bytes();
    while at < b.len() && (b[at].is_ascii_whitespace() || lx.zone(at) == Zone::Comment) {
        at += 1;
    }
    at
}

/// Offsets of `needle` in `hay[from..to]` (ASCII case ignored when `any_case`).
pub(super) fn find_all(
    hay: &str,
    from: usize,
    to: usize,
    needle: &str,
    any_case: bool,
) -> Vec<usize> {
    let (h, n) = (hay.as_bytes(), needle.as_bytes());
    let mut out = Vec::new();
    if n.is_empty() || to < from + n.len() {
        return out;
    }
    for at in from..=to - n.len() {
        let same = h[at..at + n.len()]
            .iter()
            .zip(n)
            .all(|(a, b)| a == b || (any_case && a.eq_ignore_ascii_case(b)));
        if same {
            out.push(at);
        }
    }
    out
}

pub(super) fn skip_ws(b: &[u8], mut at: usize) -> usize {
    while b.get(at).is_some_and(|c| c.is_ascii_whitespace()) {
        at += 1;
    }
    at
}

/// The identifier starting at `at`.
pub(super) fn ident_at(b: &[u8], at: usize) -> &[u8] {
    let start = at.min(b.len());
    let len = b[start..].iter().take_while(|c| is_ident(**c)).count();
    &b[start..start + len]
}
