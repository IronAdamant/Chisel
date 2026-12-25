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
    /// PowerShell `<# ... #>` and `#` comments, backtick escapes.
    PowerShell,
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
        "c" | "h" | "hh" | "cc" | "cpp" | "cxx" | "hpp" | "hxx" | "inl" | "ipp" | "m" | "mm" => {
            return (Syntax::CLike, Family::C)
        }
        "cs" | "swift" | "dart" | "php" => return (Syntax::CLike, Family::Other),
        "ps1" | "psm1" | "psd1" => return (Syntax::PowerShell, Family::Script),
        "sh" | "bash" | "zsh" | "ksh" | "fish" | "yml" | "yaml" | "mk" => {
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

/// For every byte of `text`: code, comment or string literal (delegating to `crate::syntax`).
fn zones(text: &str, syntax: Syntax) -> Vec<Zone> {
    use crate::syntax::{lex_zones, PolyglotSyntax, Zone as SZone};
    let ps = match syntax {
        Syntax::Rust => PolyglotSyntax::Rust,
        Syntax::CLike => PolyglotSyntax::CLike,
        Syntax::Go => PolyglotSyntax::Go,
        Syntax::Python => PolyglotSyntax::Python,
        Syntax::PowerShell => PolyglotSyntax::PowerShell,
        Syntax::Hash => PolyglotSyntax::Hash,
        Syntax::Plain => PolyglotSyntax::Plain,
    };
    lex_zones(text, ps)
        .into_iter()
        .map(|z| match z {
            SZone::Code => Zone::Code,
            SZone::Comment => Zone::Comment,
            SZone::Str | SZone::Docstring => Zone::Str,
        })
        .collect()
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
