//! Lightweight, line-based source symbol extraction.
//!
//! The extractor intentionally avoids a full parser: it recognizes the common
//! declaration forms of each supported language with small regular expressions
//! and a few bits of indentation/brace state, skipping comments, obvious
//! control-flow keywords, minified lines and excessive symbol counts. Extracted
//! [`Symbol`]s feed the symbol index used for precise `path:line` code hints.

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use kern_storage::Symbol;

use crate::scan::language_for_path;

/// Files with any line longer than this are treated as minified and skipped.
pub const MAX_LINE_CHARS: usize = 2000;
/// Maximum number of symbols emitted for a single file.
pub const MAX_SYMBOLS_PER_FILE: usize = 2000;

/// Extract named definitions from `content`.
///
/// `language` may be supplied explicitly (for example `"rust"`, `"typescript"`,
/// `"tsx"`, `"python"`, `"csharp"`, `"shell"`, `"markdown"`, ...). When it is
/// absent or unknown, the language is inferred from `path`. The result is
/// deterministic, ordered by line and capped at [`MAX_SYMBOLS_PER_FILE`].
pub fn extract_symbols(path: &str, language: Option<&str>, content: &str) -> Vec<Symbol> {
    if content
        .lines()
        .any(|line| line.chars().count() > MAX_LINE_CHARS)
    {
        return Vec::new();
    }
    let Some(language) = normalize_language(language, path) else {
        return Vec::new();
    };
    let mut out = Collector::new();
    match language.as_str() {
        "rust" => extract_rust(content, &mut out),
        "typescript" | "javascript" => extract_js(content, &mut out),
        "python" => extract_python(content, &mut out),
        "go" => extract_go(content, &mut out),
        "java" => extract_java(content, &mut out),
        "kotlin" => extract_kotlin(content, &mut out),
        "csharp" => extract_csharp(content, &mut out),
        "c" | "cpp" => extract_c_family(content, &mut out),
        "php" => extract_php(content, &mut out),
        "ruby" => extract_ruby(content, &mut out),
        "swift" => extract_swift(content, &mut out),
        "sql" => extract_sql(content, &mut out),
        "shell" => extract_shell(content, &mut out),
        "powershell" => extract_powershell(content, &mut out),
        "markdown" => extract_markdown(content, &mut out),
        _ => {}
    }
    let lines: Vec<&str> = content.lines().collect();
    let tests_from = rust_test_module_line(&lines).unwrap_or(i64::MAX);
    out.items
        .into_iter()
        .take(MAX_SYMBOLS_PER_FILE)
        .map(|(line, name, kind)| Symbol {
            path: path.to_string(),
            terms: format!("{}|{}", symbol_terms(&name, path), doc_text(&lines, line)),
            name,
            kind: if line > tests_from { "test" } else { kind }.to_string(),
            line,
        })
        .collect()
}

/// 1-based line of the `#[cfg(test)]` attribute that opens a test module.
fn rust_test_module_line(lines: &[&str]) -> Option<i64> {
    lines
        .windows(2)
        .position(|pair| {
            pair[0].trim() == "#[cfg(test)]" && pair[1].trim_start().starts_with("mod ")
        })
        .map(|index| index as i64 + 1)
}

const MAX_DOC_CHARS: usize = 240;

/// Comment directly above a definition, or the docstring right below it.
fn doc_text(lines: &[&str], line: i64) -> String {
    let index = usize::try_from(line - 1).unwrap_or(0);
    let mut found: Vec<&str> = Vec::new();
    for text in lines[..index.min(lines.len())].iter().rev().take(14) {
        let text = text.trim();
        let attribute = text.starts_with("#[") || text.starts_with('@');
        let comment = ["//", "/*", "*", "#", "--"]
            .iter()
            .any(|marker| text.starts_with(marker));
        if attribute {
            continue;
        }
        if !comment {
            break;
        }
        found.push(text);
    }
    found.reverse();
    if found.is_empty() {
        if let Some(next) = lines.get(index + 1).map(|text| text.trim()) {
            if next.starts_with("\"\"\"") || next.starts_with("'''") {
                found.push(next);
            }
        }
    }
    let text = found
        .iter()
        .map(|part| part.trim_matches(|ch: char| "/*#!-\"' ".contains(ch)))
        .collect::<Vec<_>>()
        .join(" ");
    text.chars().take(MAX_DOC_CHARS).collect()
}

struct Collector {
    items: Vec<(i64, String, &'static str)>,
}

impl Collector {
    fn new() -> Self {
        Self { items: Vec::new() }
    }

    fn full(&self) -> bool {
        self.items.len() >= MAX_SYMBOLS_PER_FILE
    }

    fn push(&mut self, line: i64, name: &str, kind: &'static str) {
        let name = name.trim();
        if !name.is_empty() && !self.full() {
            self.items.push((line, name.to_string(), kind));
        }
    }
}

fn normalize_language(language: Option<&str>, path: &str) -> Option<String> {
    let raw = language
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
        .or_else(|| language_for_path(path))?;
    let mapped = match raw.as_str() {
        "rs" | "rust" => "rust",
        "ts" | "tsx" | "typescript" => "typescript",
        "js" | "jsx" | "mjs" | "cjs" | "javascript" => "javascript",
        "py" | "python" => "python",
        "go" => "go",
        "java" => "java",
        "kt" | "kts" | "kotlin" => "kotlin",
        "cs" | "c#" | "csharp" => "csharp",
        "c" | "c_header" | "h" => "c",
        "cpp" | "c++" | "cc" | "cxx" | "hpp" | "hh" => "cpp",
        "php" => "php",
        "rb" | "ruby" => "ruby",
        "swift" => "swift",
        "sql" => "sql",
        "sh" | "bash" | "zsh" | "shell" => "shell",
        "ps1" | "powershell" => "powershell",
        "md" | "mdx" | "markdown" => "markdown",
        _ => return None,
    };
    Some(mapped.to_string())
}

/// Split an identifier or path segment into lowercase words.
///
/// Separators (anything non-alphanumeric) and transitions between camelCase,
/// acronyms and digits all start a new word. Pure digit runs are kept by this
/// helper; [`symbol_terms`] drops them because they carry no search signal.
pub(crate) fn split_words(input: &str) -> Vec<String> {
    let chars: Vec<char> = input.chars().collect();
    let mut words = Vec::new();
    let mut current = String::new();
    let mut current_is_digit: Option<bool> = None;

    let flush = |current: &mut String, words: &mut Vec<String>| {
        if !current.is_empty() {
            words.push(std::mem::take(current));
        }
    };

    for index in 0..chars.len() {
        let ch = chars[index];
        if !ch.is_alphanumeric() {
            flush(&mut current, &mut words);
            current_is_digit = None;
            continue;
        }
        let is_digit = ch.is_ascii_digit();
        let mut boundary = false;
        if let Some(previous_digit) = current_is_digit {
            if !current.is_empty() && previous_digit != is_digit {
                boundary = true;
            }
        }
        if !is_digit && !current.is_empty() && current_is_digit == Some(false) {
            let previous = chars[index - 1];
            boundary = (previous.is_lowercase() && ch.is_uppercase())
                || (previous.is_uppercase()
                    && ch.is_uppercase()
                    && chars.get(index + 1).is_some_and(|next| next.is_lowercase()));
        }
        if boundary {
            flush(&mut current, &mut words);
        }
        for lower in ch.to_lowercase() {
            current.push(lower);
        }
        current_is_digit = Some(is_digit);
    }
    flush(&mut current, &mut words);
    words
}

/// Build the lowercase search terms for a symbol name plus its file path.
fn symbol_terms(name: &str, path: &str) -> String {
    let mut seen = HashSet::new();
    let mut terms = Vec::new();
    for word in split_words(name).into_iter().chain(split_words(path)) {
        if word.is_empty() || word.chars().all(|ch| ch.is_ascii_digit()) {
            continue;
        }
        if seen.insert(word.clone()) {
            terms.push(word);
        }
    }
    terms.join(" ")
}

/// Remove C-style block comments from one line while tracking multi-line
/// comment state. Also drops trailing `//` comments. String literals are
/// skipped conservatively so comment markers inside them are not misread.
fn strip_block_comments<'a>(line: &'a str, in_block: &mut bool) -> Cow<'a, str> {
    if !*in_block && !line.contains("/*") && !line.contains("//") {
        return Cow::Borrowed(line);
    }
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut index = 0usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut depth = usize::from(*in_block);
    while index < chars.len() {
        let ch = chars[index];
        if depth > 0 {
            if ch == '/' && chars.get(index + 1) == Some(&'*') {
                depth += 1;
                index += 2;
                continue;
            }
            if ch == '*' && chars.get(index + 1) == Some(&'/') {
                depth -= 1;
                index += 2;
                continue;
            }
            index += 1;
            continue;
        }
        if let Some(active_quote) = quote {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == active_quote {
                quote = None;
            }
            index += 1;
            continue;
        }
        if matches!(ch, '"' | '\'' | '`') {
            quote = Some(ch);
            out.push(ch);
            index += 1;
            continue;
        }
        if ch == '/' && chars.get(index + 1) == Some(&'*') {
            depth += 1;
            index += 2;
            continue;
        }
        if ch == '/' && chars.get(index + 1) == Some(&'/') {
            break;
        }
        out.push(ch);
        index += 1;
    }
    *in_block = depth > 0;
    Cow::Owned(out)
}

/// Net brace balance of a line, ignoring quoted strings and trailing `//`.
fn brace_delta(line: &str) -> i32 {
    let chars: Vec<char> = line.chars().collect();
    let mut delta = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if let Some(active_quote) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == active_quote {
                quote = None;
            }
            index += 1;
            continue;
        }
        if ch == '/' && chars.get(index + 1) == Some(&'/') {
            break;
        }
        if matches!(ch, '"' | '\'' | '`') {
            quote = Some(ch);
        } else if ch == '{' {
            delta += 1;
        } else if ch == '}' {
            delta -= 1;
        }
        index += 1;
    }
    delta
}

fn is_control_keyword(name: &str) -> bool {
    matches!(
        name,
        "if" | "else"
            | "for"
            | "while"
            | "switch"
            | "catch"
            | "return"
            | "do"
            | "try"
            | "finally"
            | "function"
            | "class"
            | "struct"
            | "enum"
            | "interface"
            | "namespace"
            | "new"
            | "delete"
            | "throw"
            | "sizeof"
            | "typeof"
            | "case"
            | "default"
            | "break"
            | "continue"
            | "goto"
            | "using"
            | "await"
            | "yield"
    )
}

// ---------------------------------------------------------------------------
// Rust
// ---------------------------------------------------------------------------

fn extract_rust(content: &str, out: &mut Collector) {
    static FN_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"^(?:\s*#\[[^\]]*\]\s*)*\s*(?:pub(?:\s*\([^)]*\))?\s+)?(?:default\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?(?:extern\s+(?:"[^"]*"\s+)?)?fn\s+([A-Za-z_][A-Za-z0-9_]*)"#,
        )
        .unwrap()
    });
    static TYPE_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^(?:\s*#\[[^\]]*\]\s*)*\s*(?:pub(?:\s*\([^)]*\))?\s+)?(?:struct|enum|trait|union|type)\s+([A-Za-z_][A-Za-z0-9_]*)",
        )
        .unwrap()
    });
    static MOD_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^(?:\s*#\[[^\]]*\]\s*)*\s*(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+([A-Za-z_][A-Za-z0-9_]*)",
        )
        .unwrap()
    });
    static CONST_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^(?:\s*#\[[^\]]*\]\s*)*\s*(?:pub(?:\s*\([^)]*\))?\s+)?(?:const|static)\s+(?:mut\s+)?([A-Za-z_][A-Za-z0-9_]*)",
        )
        .unwrap()
    });
    static MACRO_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:\s*#\[[^\]]*\]\s*)*\s*macro_rules!\s*([A-Za-z_][A-Za-z0-9_]*)").unwrap()
    });

    let mut in_block = false;
    for (index, raw) in content.lines().enumerate() {
        if out.full() {
            break;
        }
        let clean = strip_block_comments(raw, &mut in_block);
        let line = clean.as_ref();
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        let line_no = (index + 1) as i64;
        if let Some(captures) = FN_RE.captures(line) {
            out.push(line_no, &captures[1], "function");
        } else if let Some(captures) = TYPE_RE.captures(line) {
            out.push(line_no, &captures[1], "type");
        } else if let Some(captures) = MOD_RE.captures(line) {
            out.push(line_no, &captures[1], "module");
        } else if let Some(captures) = MACRO_RE.captures(line) {
            out.push(line_no, &captures[1], "macro");
        } else if let Some(captures) = CONST_RE.captures(line) {
            out.push(line_no, &captures[1], "constant");
        }
    }
}

// ---------------------------------------------------------------------------
// TypeScript / JavaScript
// ---------------------------------------------------------------------------

fn extract_js(content: &str, out: &mut Collector) {
    static CLASS_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:export\s+)?(?:default\s+)?(?:declare\s+)?(?:abstract\s+)?class\s+([A-Za-z_$][A-Za-z0-9_$]*)",
        )
        .unwrap()
    });
    static IFACE_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\s*(?:export\s+)?(?:declare\s+)?interface\s+([A-Za-z_$][A-Za-z0-9_$]*)")
            .unwrap()
    });
    static ENUM_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:export\s+)?(?:declare\s+)?(?:const\s+)?enum\s+([A-Za-z_$][A-Za-z0-9_$]*)",
        )
        .unwrap()
    });
    static TYPE_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:export\s+)?(?:declare\s+)?type\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*(?:<[^=]*>)?\s*=",
        )
        .unwrap()
    });
    static FUNC_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:export\s+)?(?:default\s+)?(?:declare\s+)?(?:async\s+)?function\s*\*?\s*([A-Za-z_$][A-Za-z0-9_$]*)",
        )
        .unwrap()
    });
    static ARROW_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:export\s+)?(?:const|let|var)\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*(?::[^=]+)?=\s*(?:async\s+)?(?:\([^)]*\)|[A-Za-z_$][A-Za-z0-9_$]*)\s*(?::[^=]+)?=>",
        )
        .unwrap()
    });
    static FN_EXPR_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:export\s+)?(?:const|let|var)\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*(?::[^=]+)?=\s*(?:async\s+)?function\b",
        )
        .unwrap()
    });
    static EXPORT_CONST_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\s*export\s+(?:declare\s+)?(?:const|let|var)\s+([A-Za-z_$][A-Za-z0-9_$]*)")
            .unwrap()
    });
    static METHOD_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s+(?:(?:public|private|protected|static|async|readonly|override|abstract|get|set|declare)\s+)*([A-Za-z_$][A-Za-z0-9_$]*)\s*(?:<[^>]*>)?\s*\([^)]*\)\s*(?::[^{};]+)?\{",
        )
        .unwrap()
    });

    let mut in_block = false;
    let mut depth = 0i32;
    let mut class_depths: Vec<i32> = Vec::new();
    for (index, raw) in content.lines().enumerate() {
        if out.full() {
            break;
        }
        let clean = strip_block_comments(raw, &mut in_block);
        let line = clean.as_ref();
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        let line_no = (index + 1) as i64;
        let depth_before = depth;
        let maybe_decl = may_start_js_declaration(trimmed);
        let in_class = class_depths
            .last()
            .is_some_and(|entry| depth_before > *entry);
        let class_match = if maybe_decl {
            CLASS_RE.captures(line)
        } else {
            None
        };
        let mut matched = false;

        if let Some(captures) = &class_match {
            out.push(line_no, &captures[1], "type");
            matched = true;
        } else if maybe_decl {
            if let Some(captures) = IFACE_RE.captures(line) {
                out.push(line_no, &captures[1], "type");
                matched = true;
            } else if let Some(captures) = ENUM_RE.captures(line) {
                out.push(line_no, &captures[1], "type");
                matched = true;
            } else if let Some(captures) = FUNC_RE.captures(line) {
                out.push(line_no, &captures[1], "function");
                matched = true;
            } else if let Some(captures) = ARROW_RE.captures(line) {
                out.push(line_no, &captures[1], "function");
                matched = true;
            } else if let Some(captures) = FN_EXPR_RE.captures(line) {
                out.push(line_no, &captures[1], "function");
                matched = true;
            } else if let Some(captures) = TYPE_RE.captures(line) {
                out.push(line_no, &captures[1], "type");
                matched = true;
            } else if let Some(captures) = EXPORT_CONST_RE.captures(line) {
                out.push(line_no, &captures[1], "constant");
                matched = true;
            }
        }
        if !matched && in_class {
            if let Some(captures) = METHOD_RE.captures(line) {
                let name = &captures[1];
                if !is_control_keyword(name) {
                    out.push(line_no, name, "function");
                }
            }
        }

        depth += brace_delta(line);
        if class_match.is_some() {
            class_depths.push(depth_before);
        }
        while class_depths.last().is_some_and(|entry| depth <= *entry) {
            class_depths.pop();
        }
    }
}

/// Cheap prefilter for the JavaScript/TypeScript declaration regexes. Lines
/// that cannot begin a declaration outside a class body skip all regex work.
fn may_start_js_declaration(trimmed: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "export",
        "declare",
        "default",
        "abstract",
        "class",
        "interface",
        "enum",
        "const",
        "let",
        "var",
        "function",
        "type",
        "async",
    ];
    PREFIXES.iter().any(|prefix| trimmed.starts_with(prefix))
}

// ---------------------------------------------------------------------------
// Python
// ---------------------------------------------------------------------------

fn extract_python(content: &str, out: &mut Collector) {
    static DEF_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*(?:async\s+)?def\s+([A-Za-z_][A-Za-z0-9_]*)").unwrap());
    static CLASS_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*class\s+([A-Za-z_][A-Za-z0-9_]*)").unwrap());

    let mut triple_quote: Option<&'static str> = None;
    for (index, raw) in content.lines().enumerate() {
        if out.full() {
            break;
        }
        let line = raw;
        let trimmed = line.trim();
        if let Some(delimiter) = triple_quote {
            let count = line.matches(delimiter).count();
            if count % 2 == 1 {
                triple_quote = None;
            }
            continue;
        }
        if !trimmed.starts_with('#') {
            for delimiter in ["\"\"\"", "'''"] {
                let count = line.matches(delimiter).count();
                if count % 2 == 1 {
                    triple_quote = Some(delimiter);
                }
            }
            if triple_quote.is_some() {
                continue;
            }
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let line_no = (index + 1) as i64;
        if let Some(captures) = DEF_RE.captures(line) {
            out.push(line_no, &captures[1], "function");
        } else if let Some(captures) = CLASS_RE.captures(line) {
            out.push(line_no, &captures[1], "type");
        }
    }
}

// ---------------------------------------------------------------------------
// Go
// ---------------------------------------------------------------------------

fn extract_go(content: &str, out: &mut Collector) {
    static FUNC_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\s*func\s+(?:\([^)]*\)\s*)?([A-Za-z_][A-Za-z0-9_]*)\s*(?:\[[^\]]*\])?\s*\(")
            .unwrap()
    });
    static TYPE_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*type\s+([A-Za-z_][A-Za-z0-9_]*)\b").unwrap());

    let mut in_block = false;
    for (index, raw) in content.lines().enumerate() {
        if out.full() {
            break;
        }
        let clean = strip_block_comments(raw, &mut in_block);
        let line = clean.as_ref();
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        let line_no = (index + 1) as i64;
        if let Some(captures) = FUNC_RE.captures(line) {
            out.push(line_no, &captures[1], "function");
        } else if let Some(captures) = TYPE_RE.captures(line) {
            out.push(line_no, &captures[1], "type");
        }
    }
}

// ---------------------------------------------------------------------------
// Java
// ---------------------------------------------------------------------------

fn extract_java(content: &str, out: &mut Collector) {
    static TYPE_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:(?:public|protected|private|abstract|final|static|sealed|non-sealed|strictfp)\s+)*(?:class|interface|enum|record)\s+([A-Za-z_$][A-Za-z0-9_$]*)",
        )
        .unwrap()
    });
    static METHOD_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:(?:public|protected|private|static|final|abstract|synchronized|native|default|strictfp)\s+)+(?:<[^>]+>\s*)?([A-Za-z_$][A-Za-z0-9_$<>\[\],.?\s]*?)\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*\([^;]*\)\s*(?:throws\s+[^{;]+)?[;{]",
        )
        .unwrap()
    });
    static CONSTRUCTOR_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:public|protected|private)\s+([A-Z][A-Za-z0-9_$]*)\s*\([^;]*\)\s*(?:throws\s+[^{;]+)?\{",
        )
        .unwrap()
    });
    static PACKAGE_METHOD_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:<[^>]+>\s*)?([A-Za-z_$][A-Za-z0-9_$<>\[\],.?]*(?:\s+[A-Za-z_$][A-Za-z0-9_$<>\[\],.?]*)?)\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*\([^;]*\)\s*(?:throws\s+[^{;]+)?[;{]",
        )
        .unwrap()
    });

    let mut in_block = false;
    for (index, raw) in content.lines().enumerate() {
        if out.full() {
            break;
        }
        let clean = strip_block_comments(raw, &mut in_block);
        let line = clean.as_ref();
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        let line_no = (index + 1) as i64;
        if let Some(captures) = TYPE_RE.captures(line) {
            out.push(line_no, &captures[1], "type");
        } else if let Some(captures) = CONSTRUCTOR_RE.captures(line) {
            out.push(line_no, &captures[1], "function");
        } else if let Some(captures) = METHOD_RE.captures(line) {
            let name = &captures[2];
            if !is_control_keyword(name) && !is_control_keyword(captures[1].trim()) {
                out.push(line_no, name, "function");
            }
        } else if let Some(captures) = PACKAGE_METHOD_RE.captures(line) {
            let name = &captures[2];
            let first = captures[1].split_whitespace().next().unwrap_or("");
            if !is_control_keyword(name) && !is_control_keyword(first) {
                out.push(line_no, name, "function");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Kotlin
// ---------------------------------------------------------------------------

fn extract_kotlin(content: &str, out: &mut Collector) {
    static FUN_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:(?:public|private|protected|internal|open|final|abstract|override|suspend|inline|tailrec|operator|infix|external|expect|actual|data|sealed|enum|annotation|inner|value|const|lateinit|companion)\s+)*fun\s+(?:<[^>]*>\s*)?(?:[A-Za-z_][A-Za-z0-9_.]*\.)?([A-Za-z_][A-Za-z0-9_]*)",
        )
        .unwrap()
    });
    static TYPE_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:(?:public|private|protected|internal|open|final|abstract|sealed|data|enum|annotation|inner|value|expect|actual)\s+)*(?:companion\s+)?(?:class|interface|object|typealias)\s+([A-Za-z_][A-Za-z0-9_]*)",
        )
        .unwrap()
    });
    static CONST_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\s*(?:(?:public|private|protected|internal)\s+)?const\s+val\s+([A-Za-z_][A-Za-z0-9_]*)")
            .unwrap()
    });

    let mut in_block = false;
    for (index, raw) in content.lines().enumerate() {
        if out.full() {
            break;
        }
        let clean = strip_block_comments(raw, &mut in_block);
        let line = clean.as_ref();
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        let line_no = (index + 1) as i64;
        if let Some(captures) = TYPE_RE.captures(line) {
            out.push(line_no, &captures[1], "type");
        } else if let Some(captures) = FUN_RE.captures(line) {
            out.push(line_no, &captures[1], "function");
        } else if let Some(captures) = CONST_RE.captures(line) {
            out.push(line_no, &captures[1], "constant");
        }
    }
}

// ---------------------------------------------------------------------------
// C#
// ---------------------------------------------------------------------------

fn extract_csharp(content: &str, out: &mut Collector) {
    static TYPE_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:(?:public|private|protected|internal|static|sealed|abstract|partial|readonly|ref|unsafe|new|file)\s+)*(?:class|struct|interface|enum|record(?:\s+(?:class|struct))?)\s+([A-Za-z_][A-Za-z0-9_]*)",
        )
        .unwrap()
    });
    static NAMESPACE_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*namespace\s+([A-Za-z_][A-Za-z0-9_.]*)").unwrap());
    static METHOD_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:(?:public|private|protected|internal|static|virtual|override|abstract|sealed|async|extern|unsafe|new|partial|readonly)\s+)+(?:<[^>]+>\s*)?([A-Za-z_][A-Za-z0-9_<>\[\],.?\s]*?)\s+([A-Za-z_][A-Za-z0-9_]*)\s*(?:<[^>]*>)?\s*\([^;]*\)\s*(?:where\s+[^{]+)?(?:\{|=>|;)",
        )
        .unwrap()
    });
    static CONSTRUCTOR_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:(?:public|private|protected|internal|static)\s+)+([A-Z][A-Za-z0-9_]*)\s*\([^;]*\)\s*(?::\s*(?:base|this)\s*\([^)]*\)\s*)?\{",
        )
        .unwrap()
    });

    let mut in_block = false;
    for (index, raw) in content.lines().enumerate() {
        if out.full() {
            break;
        }
        let clean = strip_block_comments(raw, &mut in_block);
        let line = clean.as_ref();
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        let line_no = (index + 1) as i64;
        if let Some(captures) = TYPE_RE.captures(line) {
            out.push(line_no, &captures[1], "type");
        } else if let Some(captures) = NAMESPACE_RE.captures(line) {
            out.push(line_no, &captures[1], "module");
        } else if let Some(captures) = CONSTRUCTOR_RE.captures(line) {
            out.push(line_no, &captures[1], "function");
        } else if let Some(captures) = METHOD_RE.captures(line) {
            let name = &captures[2];
            if !is_control_keyword(name) && !is_control_keyword(captures[1].trim()) {
                out.push(line_no, name, "function");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// C / C++
// ---------------------------------------------------------------------------

fn extract_c_family(content: &str, out: &mut Collector) {
    static TYPE_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:typedef\s+)?(class|struct|enum(?:\s+class)?|union|namespace)\s+([A-Za-z_][A-Za-z0-9_:]*)",
        )
        .unwrap()
    });
    static DEFINE_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*#\s*define\s+([A-Za-z_][A-Za-z0-9_]*)").unwrap());
    static FUNC_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:template\s*<[^>]*>\s*)?((?:[A-Za-z_][A-Za-z0-9_:<>]*|\*|&|\s)+?)\s+([A-Za-z_~][A-Za-z0-9_:~]*)\s*\([^;{}]*\)\s*(?:const\s*)?(?:noexcept(?:\s*\([^)]*\))?\s*)?(?:override\s*)?(?:final\s*)?(?:\{|;)",
        )
        .unwrap()
    });
    static CONSTRUCTOR_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:explicit\s+)?([A-Za-z_][A-Za-z0-9_:~]*)\s*\([^;{}]*\)\s*(?::\s*[^{]+)?\{",
        )
        .unwrap()
    });

    let mut in_block = false;
    for (index, raw) in content.lines().enumerate() {
        if out.full() {
            break;
        }
        let clean = strip_block_comments(raw, &mut in_block);
        let line = clean.as_ref();
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        let line_no = (index + 1) as i64;
        if trimmed.starts_with('#') {
            if let Some(captures) = DEFINE_RE.captures(line) {
                out.push(line_no, &captures[1], "constant");
            }
            continue;
        }
        if let Some(captures) = TYPE_RE.captures(line) {
            let kind = if captures[1].starts_with("namespace") {
                "module"
            } else {
                "type"
            };
            out.push(line_no, &captures[2], kind);
            continue;
        }
        if let Some(captures) = FUNC_RE.captures(line) {
            let name = &captures[2];
            let first_type = captures[1].split_whitespace().next().unwrap_or("");
            if !is_control_keyword(name) && !is_control_keyword(first_type) {
                out.push(line_no, name, "function");
                continue;
            }
        }
        if let Some(captures) = CONSTRUCTOR_RE.captures(line) {
            let name = &captures[1];
            if !is_control_keyword(name) {
                out.push(line_no, name, "function");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// PHP
// ---------------------------------------------------------------------------

fn extract_php(content: &str, out: &mut Collector) {
    static FUNC_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:(?:public|protected|private|static|final|abstract|readonly)\s+)*function\s+&?\s*([A-Za-z_][A-Za-z0-9_]*)",
        )
        .unwrap()
    });
    static TYPE_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:(?:abstract|final|readonly)\s+)*(?:class|interface|trait|enum)\s+([A-Za-z_][A-Za-z0-9_]*)",
        )
        .unwrap()
    });
    static CONST_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:(?:public|protected|private|final)\s+)*const\s+([A-Za-z_][A-Za-z0-9_]*)",
        )
        .unwrap()
    });
    static NAMESPACE_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*namespace\s+([A-Za-z_][A-Za-z0-9_\\]*)").unwrap());

    let mut in_block = false;
    for (index, raw) in content.lines().enumerate() {
        if out.full() {
            break;
        }
        let clean = strip_block_comments(raw, &mut in_block);
        let line = clean.as_ref();
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") || trimmed.starts_with('#') {
            continue;
        }
        let line_no = (index + 1) as i64;
        if let Some(captures) = TYPE_RE.captures(line) {
            out.push(line_no, &captures[1], "type");
        } else if let Some(captures) = FUNC_RE.captures(line) {
            out.push(line_no, &captures[1], "function");
        } else if let Some(captures) = NAMESPACE_RE.captures(line) {
            out.push(line_no, &captures[1], "module");
        } else if let Some(captures) = CONST_RE.captures(line) {
            out.push(line_no, &captures[1], "constant");
        }
    }
}

// ---------------------------------------------------------------------------
// Ruby
// ---------------------------------------------------------------------------

fn extract_ruby(content: &str, out: &mut Collector) {
    static DEF_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\s*def\s+(?:self\.)?([A-Za-z_][A-Za-z0-9_]*[?!=]?)").unwrap()
    });
    static CLASS_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*class\s+([A-Za-z_][A-Za-z0-9_:]*)").unwrap());
    static MODULE_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*module\s+([A-Za-z_][A-Za-z0-9_:]*)").unwrap());

    let mut in_comment_block = false;
    for (index, raw) in content.lines().enumerate() {
        if out.full() {
            break;
        }
        let trimmed = raw.trim();
        if trimmed == "=begin" || trimmed.starts_with("=begin ") {
            in_comment_block = true;
            continue;
        }
        if in_comment_block {
            if trimmed == "=end" || trimmed.starts_with("=end ") {
                in_comment_block = false;
            }
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let line_no = (index + 1) as i64;
        if let Some(captures) = DEF_RE.captures(raw) {
            out.push(line_no, &captures[1], "function");
        } else if let Some(captures) = CLASS_RE.captures(raw) {
            out.push(line_no, &captures[1], "type");
        } else if let Some(captures) = MODULE_RE.captures(raw) {
            out.push(line_no, &captures[1], "module");
        }
    }
}

// ---------------------------------------------------------------------------
// Swift
// ---------------------------------------------------------------------------

fn extract_swift(content: &str, out: &mut Collector) {
    static FUNC_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:(?:public|private|fileprivate|internal|open|final|static|class|mutating|nonmutating|override|convenience|required|indirect|dynamic|lazy|weak|unowned|async|nonisolated)\s+)*func\s+([A-Za-z_][A-Za-z0-9_]*)",
        )
        .unwrap()
    });
    static TYPE_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:(?:public|private|fileprivate|internal|open|final|indirect|nonisolated)\s+)*(?:class|struct|enum|protocol|actor|extension|typealias)\s+([A-Za-z_][A-Za-z0-9_]*)",
        )
        .unwrap()
    });

    let mut in_block = false;
    for (index, raw) in content.lines().enumerate() {
        if out.full() {
            break;
        }
        let clean = strip_block_comments(raw, &mut in_block);
        let line = clean.as_ref();
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        let line_no = (index + 1) as i64;
        if let Some(captures) = FUNC_RE.captures(line) {
            out.push(line_no, &captures[1], "function");
        } else if let Some(captures) = TYPE_RE.captures(line) {
            out.push(line_no, &captures[1], "type");
        }
    }
}

// ---------------------------------------------------------------------------
// SQL
// ---------------------------------------------------------------------------

fn clean_sql_name(raw: &str) -> String {
    let token = raw
        .trim()
        .trim_matches(|ch| matches!(ch, '"' | '`' | '[' | ']'));
    let last = token.rsplit('.').next().unwrap_or(token);
    last.trim_matches(|ch| matches!(ch, '"' | '`' | '[' | ']'))
        .to_string()
}

fn extract_sql(content: &str, out: &mut Collector) {
    static TABLE_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?i)^\s*create\s+(?:or\s+replace\s+)?(?:(?:global\s+|local\s+)?(?:temp(?:orary)?|unlogged)\s+)?table\s+(?:if\s+not\s+exists\s+)?([A-Za-z0-9_."`\[\]]+)"#,
        )
        .unwrap()
    });
    static VIEW_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?i)^\s*create\s+(?:or\s+replace\s+)?(?:(?:global\s+|local\s+)?(?:temp(?:orary)?)\s+)?(?:materialized\s+)?view\s+(?:if\s+not\s+exists\s+)?([A-Za-z0-9_."`\[\]]+)"#,
        )
        .unwrap()
    });
    static FUNCTION_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?i)^\s*create\s+(?:or\s+replace\s+)?(?:temp(?:orary)?\s+)?(?:function|procedure)\s+([A-Za-z0-9_."`\[\]]+)"#,
        )
        .unwrap()
    });

    let mut in_block = false;
    for (index, raw) in content.lines().enumerate() {
        if out.full() {
            break;
        }
        let clean = strip_block_comments(raw, &mut in_block);
        let line = clean.as_ref();
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("--") {
            continue;
        }
        let line_no = (index + 1) as i64;
        if let Some(captures) = TABLE_RE.captures(line) {
            let name = clean_sql_name(&captures[1]);
            out.push(line_no, &name, "table");
        } else if let Some(captures) = VIEW_RE.captures(line) {
            let name = clean_sql_name(&captures[1]);
            out.push(line_no, &name, "view");
        } else if let Some(captures) = FUNCTION_RE.captures(line) {
            let name = clean_sql_name(&captures[1]);
            out.push(line_no, &name, "function");
        }
    }
}

// ---------------------------------------------------------------------------
// Shell
// ---------------------------------------------------------------------------

fn extract_shell(content: &str, out: &mut Collector) {
    static KEYWORD_FN_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\s*function\s+([A-Za-z_][A-Za-z0-9_-]*)\s*(?:\(\s*\))?\s*\{?").unwrap()
    });
    static POSIX_FN_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*([A-Za-z_][A-Za-z0-9_-]*)\s*\(\s*\)\s*\{?").unwrap());

    for (index, raw) in content.lines().enumerate() {
        if out.full() {
            break;
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let line_no = (index + 1) as i64;
        if let Some(captures) = KEYWORD_FN_RE.captures(raw) {
            out.push(line_no, &captures[1], "function");
        } else if let Some(captures) = POSIX_FN_RE.captures(raw) {
            let name = &captures[1];
            if !is_control_keyword(name) {
                out.push(line_no, name, "function");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// PowerShell
// ---------------------------------------------------------------------------

fn extract_powershell(content: &str, out: &mut Collector) {
    static FUNC_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)^\s*(?:function|filter)\s+(?:(?:global|script|local|private):)?([A-Za-z_][A-Za-z0-9_-]*)",
        )
        .unwrap()
    });
    static CLASS_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^\s*class\s+([A-Za-z_][A-Za-z0-9_]*)").unwrap());

    let mut in_block = false;
    for (index, raw) in content.lines().enumerate() {
        if out.full() {
            break;
        }
        let trimmed = raw.trim();
        if in_block {
            if trimmed.contains("#>") {
                in_block = false;
            }
            continue;
        }
        if trimmed.starts_with("<#") {
            if !trimmed.contains("#>") {
                in_block = true;
            }
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let line_no = (index + 1) as i64;
        if let Some(captures) = FUNC_RE.captures(raw) {
            out.push(line_no, &captures[1], "function");
        } else if let Some(captures) = CLASS_RE.captures(raw) {
            out.push(line_no, &captures[1], "type");
        }
    }
}

// ---------------------------------------------------------------------------
// Markdown
// ---------------------------------------------------------------------------

fn extract_markdown(content: &str, out: &mut Collector) {
    let mut in_fence = false;
    for (index, raw) in content.lines().enumerate() {
        if out.full() {
            break;
        }
        let trimmed = raw.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let hashes = trimmed.chars().take_while(|ch| *ch == '#').count();
        if !(1..=3).contains(&hashes) {
            continue;
        }
        let rest = &trimmed[hashes..];
        if !(rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t')) {
            continue;
        }
        let name = rest.trim().trim_end_matches('#').trim();
        if name.is_empty() {
            continue;
        }
        out.push((index + 1) as i64, name, "heading");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(path: &str, language: Option<&str>, content: &str) -> Vec<(String, String, i64)> {
        extract_symbols(path, language, content)
            .into_iter()
            .map(|symbol| (symbol.name, symbol.kind, symbol.line))
            .collect()
    }

    #[test]
    fn rust_extracts_functions_types_modules_constants_and_skips_comments() {
        let source = r#"
// fn commented_out() {}
/* fn in_block() {} */
pub(crate) async fn acquire_lock() {}
pub struct PolicyEngine;
pub(crate) enum Mode { A }
pub trait Engine {}
pub mod symbols;
pub const MAX_TOKENS: usize = 10;
static mut GLOBAL: i32 = 0;
macro_rules! helper { () => {} }
pub const fn constant_fn() -> i32 { 1 }
impl PolicyEngine {
    pub fn open(path: &str) -> Self { todo!() }
    fn helper(&self) {
        let local = |x: i32| x;
    }
}
"#;
        let symbols = names("crates/demo/src/lib.rs", Some("rust"), source);
        let found: Vec<&str> = symbols.iter().map(|(name, _, _)| name.as_str()).collect();
        assert_eq!(
            found,
            vec![
                "acquire_lock",
                "PolicyEngine",
                "Mode",
                "Engine",
                "symbols",
                "MAX_TOKENS",
                "GLOBAL",
                "helper",
                "constant_fn",
                "open",
                "helper"
            ]
        );
        assert_eq!(symbols[0].1, "function");
        assert_eq!(symbols[1].1, "type");
        assert_eq!(symbols[4].1, "module");
        assert_eq!(symbols[5].1, "constant");
        assert!(!found.contains(&"commented_out"));
        assert!(!found.contains(&"in_block"));
        assert_eq!(symbols[0].2, 4);
    }

    #[test]
    fn typescript_and_javascript_extract_rich_declarations_and_methods() {
        let ts = r#"
// export function commented() {}
export async function loadConfig(path: string) {}
export class PolicyEngine {
  private cache = new Map<string, string>();
  public async evaluate(action: string): Promise<boolean> {
    if (action) { return true; }
    return false;
  }
  get count(): number { return 1; }
}
export interface Rule { id: string; }
export type ActionKind = "allow" | "deny";
export const DEFAULT_LIMIT = 10;
const acquireLock = (resource: string) => true;
export const helper = async function () {};
"#;
        let found: Vec<String> = names("web/src/engine.ts", Some("typescript"), ts)
            .into_iter()
            .map(|(name, _, _)| name)
            .collect();
        for expected in [
            "loadConfig",
            "PolicyEngine",
            "evaluate",
            "count",
            "Rule",
            "ActionKind",
            "DEFAULT_LIMIT",
            "acquireLock",
            "helper",
        ] {
            assert!(
                found.iter().any(|name| name == expected),
                "missing {expected} in {found:?}"
            );
        }
        assert!(!found.iter().any(|name| name == "commented"));
        assert!(!found.iter().any(|name| name == "if"));

        let js = r#"
function plain(a) { return a; }
const arrow = (b) => b + 1;
class Widget {
  render() { return "<div/>"; }
}
module.exports = { plain };
"#;
        let js_names: Vec<String> = extract_symbols("web/widget.js", None, js)
            .into_iter()
            .map(|symbol| symbol.name)
            .collect();
        assert!(js_names.contains(&"plain".to_string()));
        assert!(js_names.contains(&"arrow".to_string()));
        assert!(js_names.contains(&"Widget".to_string()));
        assert!(js_names.contains(&"render".to_string()));
    }

    #[test]
    fn python_extracts_defs_classes_and_ignores_docstrings() {
        let source = r#"
"""
class FakeInDocstring:
    def fake_method(self):
"""
# class Commented: pass
class PolicyEngine(Base):
    """Docstring with def not_a_symbol(self):"""
    async def evaluate(self, action):
        return True

def acquire_lock(resource):
    return resource
"#;
        let symbols = names("service/policy.py", Some("python"), source);
        let found: Vec<&str> = symbols.iter().map(|(name, _, _)| name.as_str()).collect();
        assert_eq!(found, vec!["PolicyEngine", "evaluate", "acquire_lock"]);
        assert_eq!(symbols[0].1, "type");
        assert_eq!(symbols[1].1, "function");
    }

    #[test]
    fn go_extracts_functions_methods_and_types() {
        let source = r#"
package main

// func commented() {}
func AcquireLock(name string) bool { return true }
func (s *Store) Open(path string) error { return nil }
type Store struct { path string }
"#;
        let symbols = names("cmd/store.go", Some("go"), source);
        let found: Vec<&str> = symbols.iter().map(|(name, _, _)| name.as_str()).collect();
        assert_eq!(found, vec!["AcquireLock", "Open", "Store"]);
        assert_eq!(symbols[2].1, "type");
    }

    #[test]
    fn java_kotlin_and_csharp_extract_types_and_methods() {
        let java = r#"
public class Store {
    private final int count;
    public Store(int count) { this.count = count; }
    public synchronized boolean acquireLock(String name) throws Exception {
        if (name == null) { return false; }
        return true;
    }
    void packagePrivate() {}
}
interface Engine {
    boolean evaluate(String query);
}
"#;
        let java_names: Vec<String> = names("src/Store.java", Some("java"), java)
            .into_iter()
            .map(|(name, _, _)| name)
            .collect();
        for expected in [
            "Store",
            "acquireLock",
            "packagePrivate",
            "Engine",
            "evaluate",
        ] {
            assert!(
                java_names.iter().any(|n| n == expected),
                "{expected} {java_names:?}"
            );
        }
        assert!(!java_names.iter().any(|n| n == "if"));

        let kotlin = r#"
data class Rule(val id: String)
class PolicyEngine {
    suspend fun evaluate(action: String): Boolean {
        if (action.isEmpty()) return false
        return true
    }
}
fun String.normalizeRule(): String = trim()
const val DEFAULT_LIMIT = 10
"#;
        let kotlin_names: Vec<String> = extract_symbols("src/Policy.kt", None, kotlin)
            .into_iter()
            .map(|s| s.name)
            .collect();
        for expected in [
            "Rule",
            "PolicyEngine",
            "evaluate",
            "normalizeRule",
            "DEFAULT_LIMIT",
        ] {
            assert!(
                kotlin_names.iter().any(|n| n == expected),
                "{expected} {kotlin_names:?}"
            );
        }

        let csharp = r#"
namespace Kern.Storage;
public sealed class Store {
    public Store(string path) {}
    public async Task<bool> AcquireLockAsync(string name) {
        return true;
    }
}
public interface IEngine { bool Evaluate(string input); }
public record Rule(string Id);
"#;
        let cs_names: Vec<String> = extract_symbols("src/Store.cs", Some("csharp"), csharp)
            .into_iter()
            .map(|s| s.name)
            .collect();
        for expected in [
            "Kern.Storage",
            "Store",
            "AcquireLockAsync",
            "IEngine",
            "Rule",
        ] {
            assert!(
                cs_names.iter().any(|n| n == expected),
                "{expected} {cs_names:?}"
            );
        }
    }

    #[test]
    fn c_cpp_extract_functions_types_and_macros_best_effort() {
        let source = r#"
#define MAX_ITEMS 10
/* int commented_function(void) { return 0; } */
typedef struct Store {
    int count;
} Store;
enum class Mode { Fast, Slow };
namespace kern {
class Engine : public Base {
public:
    explicit Engine(int count);
    bool evaluate(const std::string& input) const;
};
}
static int acquire_lock(const char* name) {
    if (name == 0) { return -1; }
    return 0;
}
int main(int argc, char** argv) {
    return 0;
}
"#;
        let found: Vec<(String, String)> = extract_symbols("src/store.cpp", Some("cpp"), source)
            .into_iter()
            .map(|s| (s.name, s.kind))
            .collect();
        let names: Vec<&str> = found.iter().map(|(n, _)| n.as_str()).collect();
        for expected in [
            "MAX_ITEMS",
            "Store",
            "Mode",
            "kern",
            "Engine",
            "evaluate",
            "acquire_lock",
            "main",
        ] {
            assert!(names.contains(&expected), "missing {expected} in {names:?}");
        }
        assert!(!names.contains(&"commented_function"));
        assert!(!names.contains(&"if"));
        assert!(found.iter().any(|(n, k)| n == "kern" && k == "module"));
    }

    #[test]
    fn php_ruby_and_swift_extract_declarations() {
        let php = r#"<?php
// function commented() {}
namespace App\Storage;
interface Store {
    public function open(): void;
}
class PolicyEngine {
    const VERSION = 1;
    private function evaluate($action) { return true; }
}
function acquire_lock($name) {}
"#;
        let php_names: Vec<String> = extract_symbols("src/store.php", Some("php"), php)
            .into_iter()
            .map(|s| s.name)
            .collect();
        for expected in [
            "App\\Storage",
            "Store",
            "open",
            "PolicyEngine",
            "VERSION",
            "evaluate",
            "acquire_lock",
        ] {
            assert!(
                php_names.iter().any(|n| n == expected),
                "{expected} {php_names:?}"
            );
        }

        let ruby = r#"
=begin
def commented; end
=end
# def also_commented; end
class PolicyEngine < Base
  def self.build
  end
  def evaluate(action)
    true
  end
end
module Kernel
end
def acquire_lock
end
"#;
        let ruby_names: Vec<String> = extract_symbols("lib/policy.rb", None, ruby)
            .into_iter()
            .map(|s| s.name)
            .collect();
        for expected in [
            "PolicyEngine",
            "build",
            "evaluate",
            "Kernel",
            "acquire_lock",
        ] {
            assert!(
                ruby_names.iter().any(|n| n == expected),
                "{expected} {ruby_names:?}"
            );
        }
        assert!(!ruby_names.iter().any(|n| n == "commented"));

        let swift = r#"
final class PolicyEngine {
    static func acquireLock(name: String) -> Bool { return true }
    func evaluate(action: String) async -> Bool { return true }
}
struct Rule {}
protocol Engine {}
extension PolicyEngine {}
"#;
        let swift_names: Vec<String> = extract_symbols("Sources/Policy.swift", None, swift)
            .into_iter()
            .map(|s| s.name)
            .collect();
        for expected in ["PolicyEngine", "acquireLock", "evaluate", "Rule", "Engine"] {
            assert!(
                swift_names.iter().any(|n| n == expected),
                "{expected} {swift_names:?}"
            );
        }
    }

    #[test]
    fn sql_shell_powershell_extract_expected_forms() {
        let sql = r#"
-- CREATE TABLE commented (id int);
/* CREATE VIEW fake AS SELECT 1; */
CREATE TABLE IF NOT EXISTS public.locks (id INT);
create or replace view "active_locks" as select * from locks;
CREATE FUNCTION expire_locks() RETURNS void AS $$ BEGIN END $$ LANGUAGE plpgsql;
CREATE OR REPLACE PROCEDURE cleanup_locks() LANGUAGE plpgsql AS $$ BEGIN END $$;
"#;
        let sql_symbols = names("migrations/001.sql", Some("sql"), sql);
        let sql_found: Vec<(&str, &str)> = sql_symbols
            .iter()
            .map(|(name, kind, _)| (name.as_str(), kind.as_str()))
            .collect();
        assert_eq!(
            sql_found,
            vec![
                ("locks", "table"),
                ("active_locks", "view"),
                ("expire_locks", "function"),
                ("cleanup_locks", "function"),
            ]
        );

        let shell = r#"
#!/usr/bin/env bash
# function commented() {}
acquire_lock() {
  echo lock
}
function release_lock {
  echo release
}
function renew_lock() { :; }
if true; then echo hi; fi
"#;
        let shell_names: Vec<String> = extract_symbols("scripts/locks.sh", None, shell)
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert_eq!(
            shell_names,
            vec!["acquire_lock", "release_lock", "renew_lock"]
        );

        let ps = r#"
# function Commented { }
<#
function AlsoCommented { }
#>
function Get-Lock {
}
function global:Set-LockState() {}
filter Select-Lock { $_ }
class LockRecord {}
"#;
        let ps_names: Vec<String> = extract_symbols("scripts/locks.ps1", Some("powershell"), ps)
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert_eq!(
            ps_names,
            vec!["Get-Lock", "Set-LockState", "Select-Lock", "LockRecord"]
        );
    }

    #[test]
    fn markdown_extracts_levels_one_to_three_and_skips_fences() {
        let md = r#"# Project Overview

Intro text.

## Architecture ###

```
# Not a heading
## Also not
```

### Symbol index
#### Too deep
#hashtag
"#;
        let symbols = names("docs/design.md", Some("markdown"), md);
        let found: Vec<(&str, i64)> = symbols
            .iter()
            .map(|(name, _, line)| (name.as_str(), *line))
            .collect();
        assert_eq!(
            found,
            vec![
                ("Project Overview", 1),
                ("Architecture", 5),
                ("Symbol index", 12),
            ]
        );
        assert!(symbols.iter().all(|(_, kind, _)| kind == "heading"));
    }

    #[test]
    fn docs_are_attached_and_rust_tests_are_marked() {
        let content = "/// Drops expired locks.\n#[must_use]\nfn expire() {}\n\nfn plain() {}\n#[cfg(test)]\nmod tests {\n    fn checks() {}\n}\n";
        let symbols = extract_symbols("a.rs", Some("rust"), content);
        assert!(symbols[0].terms.ends_with("|Drops expired locks."));
        assert!(symbols[1].terms.ends_with('|'));
        assert_eq!(symbols.last().unwrap().kind, "test");
        let python = "def load(path):\n    \"\"\"Read settings.\"\"\"\n";
        let symbols = extract_symbols("a.py", Some("python"), python);
        assert!(symbols[0].terms.ends_with("|Read settings."));
    }

    #[test]
    fn terms_split_camel_snake_kebab_digits_and_path_segments() {
        let content = "pub fn acquire_lock_2FA() {}\npub struct HTTPServer {}\n";
        let symbols = extract_symbols(
            "crates/policy-engine/src/lock_store.rs",
            Some("rust"),
            content,
        );
        assert_eq!(symbols.len(), 2);
        let lock_terms: Vec<&str> = symbols[0]
            .terms
            .split([' ', '|'])
            .filter(|t| !t.is_empty())
            .collect();
        for expected in [
            "acquire", "lock", "fa", "crates", "policy", "engine", "src", "store", "rs",
        ] {
            assert!(
                lock_terms.contains(&expected),
                "{expected} in {lock_terms:?}"
            );
        }
        assert!(!lock_terms
            .iter()
            .any(|term| term.chars().all(|c| c.is_ascii_digit())));
        let mut unique = lock_terms.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), lock_terms.len(), "terms must be deduplicated");
        let server_terms: Vec<&str> = symbols[1].terms.split([' ', '|']).collect();
        assert!(server_terms.contains(&"http"));
        assert!(server_terms.contains(&"server"));
    }

    #[test]
    fn minified_and_oversized_inputs_are_skipped_or_capped() {
        let mut minified = String::from("fn ok() {}\n");
        minified.push_str(&"x".repeat(MAX_LINE_CHARS + 1));
        assert!(extract_symbols("src/min.js", Some("javascript"), &minified).is_empty());

        let many: String = (0..MAX_SYMBOLS_PER_FILE + 50)
            .map(|index| format!("fn f{index}() {{}}\n"))
            .collect();
        let symbols = extract_symbols("src/many.rs", Some("rust"), &many);
        assert_eq!(symbols.len(), MAX_SYMBOLS_PER_FILE);
        assert_eq!(symbols[0].name, "f0");
        assert_eq!(symbols[MAX_SYMBOLS_PER_FILE - 1].name, "f1999");
    }

    #[test]
    fn unknown_language_and_empty_input_return_no_symbols() {
        assert!(extract_symbols("Cargo.toml", None, "[package]\nname = \"x\"\n").is_empty());
        assert!(extract_symbols("src/lib.rs", Some("rust"), "").is_empty());
        assert!(extract_symbols("src/unknown.xyz", None, "fn foo() {}").is_empty());
    }
}
