//! Condense long, successful build/test/install logs for agent consumption.
//!
//! The module is intentionally conservative: anything it is unsure about is
//! left untouched by returning `None`. Condensed output always keeps the head,
//! the tail, summaries and every line that looks like an error, warning,
//! failure, panic, deprecation or vulnerability (with surrounding context).

/// Minimum original output size (bytes) required before condensing.
pub const MIN_OUTPUT_BYTES: usize = 6000;
/// Minimum original line count required before condensing (must be > 60).
pub const MIN_OUTPUT_LINES: usize = 61;
/// Number of leading lines always kept verbatim.
const HEAD_LINES: usize = 5;
/// Number of trailing lines always kept verbatim.
const TAIL_LINES: usize = 25;
/// Lines kept before each diagnostic trigger.
const CONTEXT_BEFORE: usize = 2;
/// Lines kept after each diagnostic trigger.
const CONTEXT_AFTER: usize = 6;

/// Result of condensing a log command's output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Condensed {
    /// Condensed text including omission markers and the full-log reference.
    pub text: String,
    /// Size in bytes of the original, unmodified output.
    pub original_bytes: usize,
    /// Number of original output lines kept (excluding Kern marker lines).
    pub kept_lines: usize,
    /// Number of original output lines omitted.
    pub omitted_lines: usize,
}

/// Whether `command` consists solely of build/test/install/lint tools and
/// harmless shell glue.
///
/// Every top-level segment (split on `&&`, `;` and newlines) must qualify.
/// Pipes, command substitution and content-reading commands make this false.
pub fn is_log_command(command: &str) -> bool {
    if command.trim().is_empty() {
        return false;
    }
    if command.contains('|')
        || command.contains('`')
        || command.contains("$(")
        || command.contains("<(")
        || command.contains(">(")
    {
        return false;
    }
    if has_unsupported_operator(command) {
        return false;
    }
    let Some(segments) = split_segments(command) else {
        return false;
    };
    let mut meaningful = 0usize;
    for segment in segments {
        let trimmed = segment.trim();
        if trimmed.is_empty() {
            continue;
        }
        meaningful += 1;
        if !segment_is_log_command(trimmed) {
            return false;
        }
    }
    meaningful > 0
}

fn has_unsupported_operator(command: &str) -> bool {
    let chars: Vec<char> = command.chars().collect();
    let mut quote: Option<char> = None;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            '<' => return true,
            '&' => {
                let prev = if i > 0 { Some(chars[i - 1]) } else { None };
                let next = chars.get(i + 1).copied();
                let prev_is_amp = prev == Some('&');
                let next_is_amp = next == Some('&');
                if prev != Some('>') && !prev_is_amp && !next_is_amp {
                    return true;
                }
            }
            _ => {}
        }
        i += 1;
    }
    false
}

fn split_segments(command: &str) -> Option<Vec<String>> {
    let chars: Vec<char> = command.chars().collect();
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if let Some(q) = quote {
            current.push(ch);
            if ch == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match ch {
            '\'' | '"' => {
                quote = Some(ch);
                current.push(ch);
                i += 1;
            }
            '\n' | '\r' | ';' => {
                push_segment(&mut segments, &mut current);
                i += 1;
            }
            '&' if chars.get(i + 1) == Some(&'&') => {
                push_segment(&mut segments, &mut current);
                i += 2;
            }
            _ => {
                current.push(ch);
                i += 1;
            }
        }
    }
    if quote.is_some() {
        return None;
    }
    push_segment(&mut segments, &mut current);
    Some(segments)
}

fn push_segment(segments: &mut Vec<String>, current: &mut String) {
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        segments.push(trimmed.to_string());
    }
    current.clear();
}

fn split_words(segment: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    for ch in segment.chars() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                current.push(ch);
                in_word = true;
            }
            continue;
        }
        match ch {
            '\'' | '"' => {
                quote = Some(ch);
                in_word = true;
            }
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut current));
                    in_word = false;
                }
            }
            c => {
                current.push(c);
                in_word = true;
            }
        }
    }
    if quote.is_some() {
        return None;
    }
    if in_word {
        words.push(current);
    }
    Some(words)
}

fn normalize_command_name(token: &str) -> String {
    let base = token.rsplit(['/', '\\']).next().unwrap_or(token);
    let lower = base.to_ascii_lowercase();
    for suffix in [".exe", ".cmd", ".bat", ".com"] {
        if let Some(stripped) = lower.strip_suffix(suffix) {
            return stripped.to_string();
        }
    }
    lower
}

fn is_env_assignment(token: &str) -> bool {
    let Some((name, _value)) = token.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_powershell_assignment(segment: &str) -> bool {
    let trimmed = segment.trim_start();
    if !trimmed.starts_with('$') {
        return false;
    }
    let Some((lhs, rhs)) = trimmed.split_once('=') else {
        return false;
    };
    if lhs.contains('(') || lhs.contains(')') || rhs.contains('(') || rhs.contains(')') {
        return false;
    }
    let lhs = lhs.trim().to_ascii_lowercase();
    lhs.starts_with("$env:")
        || matches!(
            lhs.as_str(),
            "$erroractionpreference"
                | "$progresspreference"
                | "$warningpreference"
                | "$verbosepreference"
                | "$informationpreference"
                | "$outputencoding"
        )
}

fn segment_is_log_command(segment: &str) -> bool {
    if is_powershell_assignment(segment) {
        return true;
    }
    let Some(tokens) = split_words(segment) else {
        return false;
    };
    if tokens.is_empty() {
        return true;
    }
    let mut index = 0;
    while index < tokens.len() && is_env_assignment(&tokens[index]) {
        index += 1;
    }
    if index == tokens.len() {
        return true;
    }
    if normalize_command_name(&tokens[index]) == "env" {
        index += 1;
        while index < tokens.len() && is_env_assignment(&tokens[index]) {
            index += 1;
        }
        if index == tokens.len() {
            return false;
        }
        if tokens[index].starts_with('-') {
            return false;
        }
    }
    let command = normalize_command_name(&tokens[index]);
    let args = &tokens[index + 1..];
    match command.as_str() {
        "cd" | "export" | "set" | "echo" | "set-location" | "true" | ":" => true,
        "cargo" => cargo_is_build_command(args),
        "npm" | "pnpm" | "yarn" | "bun" => node_package_manager_is_build_command(args),
        "npx" => npx_is_build_command(args),
        "pytest" => true,
        "python" | "python3" | "py" => python_module_is_build_command(args),
        "go" => matches!(first_positional(args), Some("build" | "test" | "vet")),
        "make" => true,
        "cmake" => args.iter().any(|arg| arg == "--build"),
        "mvn" | "gradle" | "mvnw" | "gradlew" => true,
        "dotnet" => matches!(first_positional(args), Some("build" | "test" | "restore")),
        "docker" => docker_is_build_command(args),
        "docker-compose" => matches!(first_positional(args), Some("build" | "pull")),
        "pip" | "pip3" => matches!(first_positional(args), Some("install")),
        "uv" => matches!(first_positional(args), Some("sync")),
        "poetry" => matches!(first_positional(args), Some("install")),
        "bundle" => matches!(first_positional(args), Some("install")),
        "composer" => matches!(first_positional(args), Some("install")),
        "swift" => matches!(first_positional(args), Some("build" | "test")),
        _ => false,
    }
}

fn first_positional(args: &[String]) -> Option<&str> {
    args.iter()
        .find(|arg| !arg.starts_with('-'))
        .map(String::as_str)
}

fn cargo_is_build_command(args: &[String]) -> bool {
    let mut index = 0;
    while index < args.len() && args[index].starts_with('+') {
        index += 1;
    }
    matches!(
        args.get(index).map(String::as_str),
        Some("build" | "check" | "test" | "clippy")
    )
}

fn node_package_manager_is_build_command(args: &[String]) -> bool {
    let positional: Vec<&str> = args
        .iter()
        .filter(|arg| !arg.starts_with('-'))
        .map(String::as_str)
        .collect();
    let Some(first) = positional.first().copied() else {
        return false;
    };
    match first {
        "install" | "ci" | "test" => true,
        "run" => matches!(positional.get(1).copied(), Some("build" | "test" | "lint")),
        _ => false,
    }
}

fn npx_is_build_command(args: &[String]) -> bool {
    let positional: Vec<&str> = args
        .iter()
        .filter(|arg| !arg.starts_with('-'))
        .map(String::as_str)
        .collect();
    let Some(tool) = positional.first().copied() else {
        return false;
    };
    match tool {
        "tsc" | "vitest" | "jest" | "eslint" => true,
        "playwright" => positional.get(1).copied() == Some("test"),
        _ => false,
    }
}

fn python_module_is_build_command(args: &[String]) -> bool {
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        if arg == "-m" {
            return match args.get(index + 1).map(String::as_str) {
                Some("pytest") => true,
                Some("pip") => matches!(args.get(index + 2).map(String::as_str), Some("install")),
                _ => false,
            };
        }
        if !arg.starts_with('-') {
            return false;
        }
        index += 1;
    }
    false
}

fn docker_is_build_command(args: &[String]) -> bool {
    let Some(first) = first_positional(args) else {
        return false;
    };
    match first {
        "build" => true,
        "compose" => {
            let rest: Vec<&str> = args
                .iter()
                .skip_while(|arg| arg.as_str() != "compose")
                .skip(1)
                .filter(|arg| !arg.starts_with('-'))
                .map(String::as_str)
                .collect();
            matches!(rest.first().copied(), Some("build" | "pull"))
        }
        _ => false,
    }
}

/// Condense a successful log command's output, or return `None` to leave it
/// untouched.
///
/// Returns `None` for non-log commands, outputs that are not both larger than
/// 6000 bytes and longer than 60 lines, and outputs where keeping the required
/// context would exceed 60% of the original size or save fewer than 3000 bytes.
pub fn condense_output(command: &str, output: &str, full_log_ref: &str) -> Option<Condensed> {
    if !is_log_command(command) {
        return None;
    }
    if output.len() <= MIN_OUTPUT_BYTES {
        return None;
    }
    let stripped = strip_ansi(output);
    let lines = normalize_lines(&stripped);
    if lines.len() < MIN_OUTPUT_LINES {
        return None;
    }
    let total_lines = lines.len();
    let mut keep = vec![false; total_lines];
    for flag in keep.iter_mut().take(HEAD_LINES.min(total_lines)) {
        *flag = true;
    }
    let tail_start = total_lines.saturating_sub(TAIL_LINES);
    for flag in keep.iter_mut().skip(tail_start) {
        *flag = true;
    }
    for (index, line) in lines.iter().enumerate() {
        let (trigger, summary) = line_flags(line);
        if trigger {
            let start = index.saturating_sub(CONTEXT_BEFORE);
            let end = (index + CONTEXT_AFTER + 1).min(total_lines);
            for flag in &mut keep[start..end] {
                *flag = true;
            }
        }
        if summary {
            keep[index] = true;
        }
    }

    let mut text = String::with_capacity(stripped.len().min(output.len()));
    let mut kept_lines = 0usize;
    let mut first = true;
    let mut index = 0;
    while index < total_lines {
        if keep[index] {
            append_line(&mut text, lines[index], &mut first);
            kept_lines += 1;
            index += 1;
        } else {
            let start = index;
            while index < total_lines && !keep[index] {
                index += 1;
            }
            let omitted = index - start;
            let marker = format!("[kern: {omitted} routine lines omitted]");
            append_line(&mut text, &marker, &mut first);
        }
    }
    let footer = format!("[kern: full output ({total_lines} lines) saved at {full_log_ref}]");
    append_line(&mut text, &footer, &mut first);

    let original_bytes = output.len();
    let kept_bytes = text.len();
    if (kept_bytes as u128) * 100 > (original_bytes as u128) * 60 {
        return None;
    }
    if original_bytes.saturating_sub(kept_bytes) < MIN_BYTES_SAVED {
        return None;
    }
    let omitted_lines = total_lines - kept_lines;
    Some(Condensed {
        text,
        original_bytes,
        kept_lines,
        omitted_lines,
    })
}

/// Minimum number of bytes the condensed output must save.
const MIN_BYTES_SAVED: usize = 3000;

fn append_line(text: &mut String, line: &str, first: &mut bool) {
    if !*first {
        text.push('\n');
    }
    text.push_str(line);
    *first = false;
}

fn strip_ansi(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b {
            i += 1;
            if i >= bytes.len() {
                break;
            }
            match bytes[i] {
                b'[' => {
                    i += 1;
                    while i < bytes.len() {
                        let byte = bytes[i];
                        i += 1;
                        if (0x40..=0x7e).contains(&byte) {
                            break;
                        }
                    }
                }
                b']' => {
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1b && bytes.get(i + 1) == Some(&b'\\') {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                }
                b'P' | b'^' | b'_' | b'X' => {
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == 0x1b && bytes.get(i + 1) == Some(&b'\\') {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                }
                _ => {
                    i += 1;
                }
            }
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    match String::from_utf8(out) {
        Ok(text) => text,
        Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
    }
}

fn normalize_lines(stripped: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut rest = stripped;
    while !rest.is_empty() {
        let (line, next) = match rest.find('\n') {
            Some(pos) => (&rest[..pos], Some(&rest[pos + 1..])),
            None => (rest, None),
        };
        lines.push(collapse_carriage_returns(line));
        match next {
            Some(next) => rest = next,
            None => break,
        }
    }
    lines
}

fn collapse_carriage_returns(line: &str) -> &str {
    let line = line.trim_end_matches('\r');
    match line.rfind('\r') {
        Some(pos) => &line[pos + 1..],
        None => line,
    }
}

fn is_trigger_token(token: &[u8]) -> bool {
    let Some(&first) = token.first() else {
        return false;
    };
    match first.to_ascii_lowercase() {
        b'e' => {
            token.eq_ignore_ascii_case(b"error")
                || token.eq_ignore_ascii_case(b"errors")
                || token.eq_ignore_ascii_case(b"errored")
        }
        b'w' => token.eq_ignore_ascii_case(b"warning") || token.eq_ignore_ascii_case(b"warnings"),
        b'f' => {
            token.eq_ignore_ascii_case(b"failure")
                || token.eq_ignore_ascii_case(b"failures")
                || token.eq_ignore_ascii_case(b"fail")
                || token.eq_ignore_ascii_case(b"fails")
                || token.eq_ignore_ascii_case(b"failed")
                || token.eq_ignore_ascii_case(b"failing")
        }
        b'p' => {
            token.eq_ignore_ascii_case(b"panic")
                || token.eq_ignore_ascii_case(b"panics")
                || token.eq_ignore_ascii_case(b"panicked")
        }
        b'd' => {
            token.eq_ignore_ascii_case(b"deprecation")
                || token.eq_ignore_ascii_case(b"deprecations")
                || token.eq_ignore_ascii_case(b"deprecated")
                || token.eq_ignore_ascii_case(b"deprecating")
        }
        b'v' => {
            token.eq_ignore_ascii_case(b"vulnerability")
                || token.eq_ignore_ascii_case(b"vulnerabilities")
                || token.eq_ignore_ascii_case(b"vulnerable")
        }
        _ => false,
    }
}

fn is_summary_token(token: &[u8]) -> bool {
    let Some(&first) = token.first() else {
        return false;
    };
    match first.to_ascii_lowercase() {
        b'p' => token.eq_ignore_ascii_case(b"passed"),
        b'f' => {
            token.eq_ignore_ascii_case(b"finished")
                || token.eq_ignore_ascii_case(b"funcs")
                || token.eq_ignore_ascii_case(b"functions")
        }
        b't' => token.eq_ignore_ascii_case(b"total"),
        b'c' => token.eq_ignore_ascii_case(b"coverage"),
        b's' => token.eq_ignore_ascii_case(b"stmts") || token.eq_ignore_ascii_case(b"statements"),
        b'b' => token.eq_ignore_ascii_case(b"branch") || token.eq_ignore_ascii_case(b"branches"),
        b'l' => token.eq_ignore_ascii_case(b"line") || token.eq_ignore_ascii_case(b"lines"),
        _ => false,
    }
}

fn line_flags(line: &str) -> (bool, bool) {
    let bytes = line.as_bytes();
    let mut trigger = false;
    let mut summary = !bytes.is_empty()
        && (contains_ci(bytes, b"test result:")
            || contains_ci(bytes, b"tests:")
            || contains_ci(bytes, b"built in")
            || contains_ci(bytes, b"all files"));
    let has_percent = bytes.contains(&b'%');
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte.is_ascii_alphanumeric() || byte == b'_' {
            let start = index;
            index += 1;
            while index < bytes.len()
                && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_')
            {
                index += 1;
            }
            let token = &bytes[start..index];
            let zero_count = is_zero_count_prefix(bytes, start);
            if !zero_count && is_trigger_token(token) {
                trigger = true;
            }
            if is_summary_token(token)
                && (!matches!(token[0].to_ascii_lowercase(), b'l') || has_percent)
            {
                summary = true;
            }
        } else {
            index += 1;
        }
    }
    (trigger, summary)
}

fn is_zero_count_prefix(bytes: &[u8], token_start: usize) -> bool {
    let mut index = token_start;
    while index > 0 && matches!(bytes[index - 1], b' ' | b'\t' | b',') {
        index -= 1;
    }
    let end = index;
    while index > 0 && bytes[index - 1].is_ascii_digit() {
        index -= 1;
    }
    if index < end {
        return bytes[index..end].iter().all(|&byte| byte == b'0');
    }
    let word_end = index;
    while index > 0 && bytes[index - 1].is_ascii_alphabetic() {
        index -= 1;
    }
    let word = &bytes[index..word_end];
    word.eq_ignore_ascii_case(b"no") || word.eq_ignore_ascii_case(b"zero")
}

fn contains_ci(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if needle.len() > haystack.len() {
        return false;
    }
    let first = needle[0].to_ascii_lowercase();
    let limit = haystack.len() - needle.len();
    let mut i = 0;
    while i <= limit {
        if haystack[i].to_ascii_lowercase() == first
            && haystack[i..i + needle.len()]
                .iter()
                .zip(needle)
                .all(|(a, b)| a.eq_ignore_ascii_case(b))
        {
            return true;
        }
        i += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;
    use std::time::{Duration, Instant};

    fn cargo_test_log(test_count: usize) -> String {
        let mut out = String::new();
        for i in 0..14 {
            writeln!(
                out,
                "   Compiling kern-part-{i} v0.2.0 (C:\\repo\\crates\\kern-part-{i})"
            )
            .unwrap();
        }
        writeln!(
            out,
            "    Finished `test` profile [unoptimized + debuginfo] target(s) in 12.34s"
        )
        .unwrap();
        writeln!(
            out,
            "     Running unittests src\\lib.rs (target\\debug\\deps\\kern-abc)"
        )
        .unwrap();
        writeln!(out, "running {test_count} tests").unwrap();
        for i in 0..test_count {
            writeln!(out, "test module::case_{i:03} ... ok").unwrap();
        }
        writeln!(out).unwrap();
        writeln!(
            out,
            "test result: ok. {test_count} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.42s"
        )
        .unwrap();
        out
    }

    fn npm_install_log() -> String {
        let mut out = String::new();
        writeln!(
            out,
            "npm warn deprecated inflight@1.0.6: This module is not supported"
        )
        .unwrap();
        for i in 0..180 {
            writeln!(
                out,
                "npm http fetch GET 200 https://registry.npmjs.org/pkg-{i} 23ms (cache miss)"
            )
            .unwrap();
        }
        writeln!(out, "added 523 packages, and audited 524 packages in 8s").unwrap();
        writeln!(out, "123 packages are looking for funding").unwrap();
        writeln!(out, "  run `npm fund` for details").unwrap();
        writeln!(out, "found 0 vulnerabilities").unwrap();
        out
    }

    fn vitest_log() -> String {
        let mut out = String::new();
        writeln!(out, " RUN  v2.1.8 C:/repo").unwrap();
        for i in 0..140 {
            writeln!(
                out,
                " \u{2713} tests/unit/case_{i:03}.test.ts (2 tests) 3ms"
            )
            .unwrap();
        }
        for i in 0..40 {
            writeln!(out, " \u{2713} src/feature_{i:03}.ts (1 test) 1ms").unwrap();
        }
        writeln!(out, " Test Files  80 passed (80)").unwrap();
        writeln!(out, "      Tests  300 passed (300)").unwrap();
        writeln!(out, "   Start at  10:00:00").unwrap();
        writeln!(out, "   Duration  4.21s").unwrap();
        writeln!(out, " % Coverage report from v8").unwrap();
        writeln!(
            out,
            " File      | % Stmts | % Branch | % Funcs | % Lines | Uncovered Line #s"
        )
        .unwrap();
        writeln!(
            out,
            " All files |   91.20 |    84.00 |   90.00 |    91.20 |"
        )
        .unwrap();
        out
    }

    fn pytest_log() -> String {
        let mut out = String::new();
        writeln!(
            out,
            "============================= test session starts =============================="
        )
        .unwrap();
        writeln!(
            out,
            "platform win32 -- Python 3.12.0, pytest-8.3.0, pluggy-1.5.0"
        )
        .unwrap();
        writeln!(out, "rootdir: C:\\repo").unwrap();
        writeln!(out, "collected 240 items").unwrap();
        for i in 0..80 {
            writeln!(
                out,
                "tests/test_module_{i:03}.py ......                                      [ {}%]",
                i + 1
            )
            .unwrap();
        }
        writeln!(
            out,
            "============================= 240 passed in 2.34s =============================="
        )
        .unwrap();
        out
    }

    fn docker_build_log() -> String {
        let mut out = String::new();
        writeln!(out, "[+] Building 12.3s (15/15) FINISHED").unwrap();
        writeln!(out, " => [internal] load build definition from Dockerfile").unwrap();
        writeln!(
            out,
            " => [internal] load metadata for docker.io/library/rust:1.89"
        )
        .unwrap();
        for i in 0..150 {
            writeln!(
                out,
                " => [internal] cached layer {i:03} b3f1a2c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0"
            )
            .unwrap();
        }
        writeln!(out, " => [8/8] RUN cargo build --release").unwrap();
        writeln!(out, " => => writing image sha256:abc123").unwrap();
        writeln!(out, " => => naming to docker.io/library/app:latest").unwrap();
        writeln!(out, " => DONE 0.1s").unwrap();
        writeln!(out, "BUILD SUCCESSFUL in 12.3s").unwrap();
        out
    }

    fn tsc_log() -> String {
        let mut out = String::new();
        writeln!(out, "[10:00:00] Building project references...").unwrap();
        for i in 0..160 {
            writeln!(out, "C:/repo/src/features/feature_{i:03}/module.ts").unwrap();
        }
        out
    }

    fn line_count(text: &str) -> usize {
        text.lines().count()
    }

    #[test]
    fn command_table_bash_and_powershell() {
        let positives = [
            "cargo test",
            "cargo build --release",
            "cargo check --workspace --all-targets",
            "cargo clippy --workspace --all-targets -- -D warnings",
            "cargo +nightly test --all-features",
            "cargo test 2>&1",
            "cd crates/kern-context && cargo test",
            "export RUST_BACKTRACE=1; cargo test",
            "set -euo pipefail && cargo build && cargo test --release",
            "FOO=bar BAZ='a b' npm ci",
            "env CI=true npm install",
            "echo 'starting'; npm test",
            "npm run build",
            "npm run test -- --runInBand",
            "npm run lint",
            "pnpm install --frozen-lockfile",
            "yarn test",
            "bun install",
            "npx tsc --noEmit",
            "npx vitest run",
            "npx jest --ci",
            "npx eslint .",
            "npx playwright test",
            "npx -y vitest run",
            "pytest -q",
            "python -m pytest tests/",
            "python3 -m pytest",
            "python -m pip install -e .",
            "go build ./...",
            "go test ./...",
            "go vet ./...",
            "make -j4",
            "cmake --build build --config Release",
            "mvn -q test",
            "gradle test",
            "./gradlew build",
            "./mvnw test",
            "dotnet build",
            "dotnet test --no-build",
            "dotnet restore",
            "docker build -t app .",
            "docker compose build",
            "docker compose pull",
            "docker-compose build",
            "pip install -r requirements.txt",
            "pip3 install pytest",
            "uv sync",
            "poetry install",
            "bundle install",
            "composer install",
            "swift build",
            "swift test",
            "cargo test\ncargo build",
            "cd project\nexport X=1\ngo test ./...",
            "cd C:\\repo; cargo test",
            "Set-Location C:\\repo; npm.cmd install",
            "$env:RUST_LOG = 'debug'; cargo test",
            "$ErrorActionPreference = 'Stop'; npm test",
            "cd C:\\repo && npm.cmd test",
            ".\\gradlew.bat build",
            "C:\\tools\\cargo.exe test",
            "npx.cmd tsc --noEmit",
            "echo 'start'; dotnet test",
            "cd C:\\repo\ncargo test",
        ];
        for command in positives {
            assert!(is_log_command(command), "expected log command: {command:?}");
        }

        let negatives = [
            "cargo run",
            "cargo run --release",
            "cargo run --example demo",
            "cargo build | grep warning",
            "cargo test 2>&1 | tail -n 50",
            "cargo test | head",
            "pytest | sed -n '1,20p'",
            "make | awk '{print $1}'",
            "cargo test | rg error",
            "cargo test | wc -l",
            "cat Cargo.toml",
            "cat Cargo.toml && cargo test",
            "sed -n '1,20p' log.txt",
            "git diff",
            "git log -5",
            "git show HEAD",
            "ls -la",
            "find . -name '*.rs'",
            "curl https://example.com",
            "node script.js",
            "python script.py",
            "bash -c 'cargo test'",
            "sh -c 'npm test'",
            "echo hi && cat log",
            "npm run dev",
            "npm start",
            "npm exec something",
            "npx playwright install",
            "cargo fmt --check",
            "cargo doc",
            "cargo install ripgrep",
            "go run ./cmd/server",
            "docker run alpine",
            "docker compose up",
            "uv run pytest",
            "pip freeze",
            "python -c 'print(1)'",
            "FOO=bar cat log",
            "cd /tmp && cat log",
            "cargo test; echo done | grep done",
            "cargo test || true",
            "cargo test &",
            "echo $(cargo --version)",
            "echo `date`",
            "echo hi < file",
            "make && rm -rf build",
            "Get-Content Cargo.toml; cargo test",
            "Get-ChildItem; npm test",
            "cargo test | Select-String error",
            "npm test | Select-Object -First 20",
            "cat log.txt && cargo build",
            "Select-String error log.txt",
            "node .\\script.js",
            "python .\\script.py",
            "$x = Get-Content Cargo.toml; cargo test",
            "& cargo test",
            "",
            "   ",
        ];
        for command in negatives {
            assert!(
                !is_log_command(command),
                "expected non-log command: {command:?}"
            );
        }
    }

    #[test]
    fn condenses_cargo_test_log() {
        let log = cargo_test_log(240);
        assert!(log.len() > 6000);
        let total = line_count(&log);
        assert!(total > 60);
        let result = condense_output("cargo test", &log, "logs/cargo-test.txt").expect("condensed");
        assert_eq!(result.original_bytes, log.len());
        assert_eq!(result.kept_lines + result.omitted_lines, total);
        assert!(result.omitted_lines > 0);
        let out_lines: Vec<&str> = result.text.lines().collect();
        let in_lines: Vec<&str> = log.lines().collect();
        assert_eq!(&out_lines[..5], &in_lines[..5]);
        assert_eq!(
            &out_lines[out_lines.len() - 26..out_lines.len() - 1],
            &in_lines[total - 25..]
        );
        assert!(result
            .text
            .contains("test result: ok. 240 passed; 0 failed"));
        assert!(result.text.contains("Finished `test` profile"));
        assert!(result
            .text
            .lines()
            .any(|line| line.starts_with("[kern: ") && line.ends_with(" routine lines omitted]")));
        let expected_footer =
            format!("[kern: full output ({total} lines) saved at logs/cargo-test.txt]");
        assert_eq!(out_lines.last().copied(), Some(expected_footer.as_str()));
        assert!(result.text.len() * 100 < log.len() * 60);
        assert_eq!(
            condense_output("cargo test", &log, "logs/cargo-test.txt"),
            Some(result)
        );
    }

    #[test]
    fn condenses_npm_vitest_pytest_docker_and_tsc_logs() {
        let cases = [
            ("npm install", npm_install_log(), "npm install"),
            ("npx vitest run", vitest_log(), "npx vitest run"),
            ("pytest", pytest_log(), "pytest"),
            ("docker build", docker_build_log(), "docker build -t app ."),
            (
                "npx tsc --noEmit",
                tsc_log(),
                "npx tsc --noEmit --listFiles",
            ),
        ];
        for (label, log, command) in cases {
            assert!(log.len() > 6000, "{label} log too small: {}", log.len());
            assert!(line_count(&log) > 60, "{label} log too short");
            let result = condense_output(command, &log, "logs/out.txt")
                .unwrap_or_else(|| panic!("{label} was not condensed"));
            assert!(result.text.len() < log.len(), "{label} did not shrink");
            assert!(result.text.len() * 100 <= log.len() * 60, "{label} ratio");
            assert!(log.len() - result.text.len() >= 3000, "{label} savings");
            let in_lines: Vec<&str> = log.lines().collect();
            let out_lines: Vec<&str> = result.text.lines().collect();
            let total = in_lines.len();
            assert_eq!(result.kept_lines + result.omitted_lines, total, "{label}");
            assert_eq!(&out_lines[..5], &in_lines[..5], "{label} head");
            assert_eq!(
                &out_lines[out_lines.len() - 26..out_lines.len() - 1],
                &in_lines[total - 25..],
                "{label} tail"
            );
            assert!(
                result.text.ends_with(&format!(
                    "[kern: full output ({total} lines) saved at logs/out.txt]"
                )),
                "{label} footer"
            );
        }

        let npm = condense_output("npm install", &npm_install_log(), "r").unwrap();
        assert!(npm.text.contains("npm warn deprecated"));
        assert!(npm.text.contains("found 0 vulnerabilities"));
        let vitest = condense_output("npx vitest run", &vitest_log(), "r").unwrap();
        assert!(vitest.text.contains("Tests  300 passed (300)"));
        assert!(vitest.text.contains("All files |   91.20"));
        let pytest = condense_output("pytest", &pytest_log(), "r").unwrap();
        assert!(pytest.text.contains("240 passed in 2.34s"));
        let docker = condense_output("docker build .", &docker_build_log(), "r").unwrap();
        assert!(docker.text.contains("BUILD SUCCESSFUL in 12.3s"));
        let tsc = condense_output("npx tsc --noEmit --listFiles", &tsc_log(), "r").unwrap();
        assert!(tsc
            .text
            .contains("C:/repo/src/features/feature_159/module.ts"));
    }

    #[test]
    fn embedded_failure_in_middle_is_kept_with_context() {
        let mut log = String::new();
        for i in 0..14 {
            writeln!(
                log,
                "   Compiling kern-part-{i} v0.2.0 (C:\\repo\\crates\\kern-part-{i})"
            )
            .unwrap();
        }
        for i in 0..120 {
            writeln!(log, "test module::case_{i:03} ... ok").unwrap();
        }
        writeln!(log, "failures:").unwrap();
        writeln!(log, "---- module::case_mid stdout ----").unwrap();
        writeln!(
            log,
            "thread 'module::case_mid' panicked at src/lib.rs:42:5:"
        )
        .unwrap();
        writeln!(log, "assertion `left == right` failed").unwrap();
        writeln!(log, "  left: 1").unwrap();
        writeln!(log, "  right: 2").unwrap();
        writeln!(log, "stack backtrace line one").unwrap();
        writeln!(log, "stack backtrace line two").unwrap();
        writeln!(
            log,
            "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace"
        )
        .unwrap();
        writeln!(log, "routine line after window 1").unwrap();
        writeln!(log, "routine line after window 2").unwrap();
        writeln!(log, "routine line after window 3").unwrap();
        for i in 0..120 {
            writeln!(log, "test module::tail_{i:03} ... ok").unwrap();
        }
        writeln!(log, "test result: FAILED. 239 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.50s").unwrap();

        let result = condense_output("cargo test", &log, "logs/fail.txt").expect("condensed");
        let out: Vec<&str> = result.text.lines().collect();
        let expect_present = [
            "failures:",
            "---- module::case_mid stdout ----",
            "thread 'module::case_mid' panicked at src/lib.rs:42:5:",
            "assertion `left == right` failed",
            "  left: 1",
            "  right: 2",
            "stack backtrace line one",
            "stack backtrace line two",
            "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace",
            "routine line after window 1",
        ];
        for expected in expect_present {
            assert!(
                out.contains(&expected),
                "missing expected failure context line: {expected}"
            );
        }
        assert!(!out.contains(&"routine line after window 2"));
        assert!(!out.contains(&"routine line after window 3"));
        assert!(result
            .text
            .contains("test result: FAILED. 239 passed; 1 failed"));
    }

    #[test]
    fn property_every_diagnostic_line_is_present() {
        // Deterministic pseudo-random placement of real diagnostics in otherwise
        // routine logs; every input line with error/warning tokens must survive.
        for seed in 0..12usize {
            let mut log = String::new();
            for i in 0..260 {
                let state = (i * 7919 + seed * 104729) % 97;
                if state == 0 {
                    writeln!(log, "error[E0425]: cannot find value `v_{i}` in scope").unwrap();
                } else if state == 1 {
                    writeln!(log, "warning: unused variable `x_{i}`").unwrap();
                } else {
                    writeln!(
                        log,
                        "npm http fetch GET 200 https://registry.example/pkg-{i} 12ms"
                    )
                    .unwrap();
                }
            }
            let result = condense_output("npm install", &log, "logs/p.txt")
                .unwrap_or_else(|| panic!("seed {seed} not condensed"));
            let output_lines: std::collections::HashSet<&str> = result.text.lines().collect();
            for line in log.lines() {
                let lower = line.to_ascii_lowercase();
                if lower.contains("error") || lower.contains("warning") {
                    assert!(
                        output_lines.contains(line),
                        "seed {seed} dropped diagnostic line: {line}"
                    );
                }
            }
        }
    }

    #[test]
    fn zero_counts_are_not_treated_as_diagnostics() {
        let mut log = String::new();
        for i in 0..140 {
            if i == 70 {
                writeln!(log, "found 0 vulnerabilities and 0 errors, 0 warnings").unwrap();
            } else {
                writeln!(
                    log,
                    "npm http fetch GET 200 https://registry.example/pkg-{i} 12ms"
                )
                .unwrap();
            }
        }
        let result = condense_output("npm install", &log, "logs/z.txt").expect("condensed");
        assert!(!result.text.contains("found 0 vulnerabilities"));
    }

    #[test]
    fn strips_ansi_collapses_cr_progress_and_handles_crlf_and_unicode() {
        let mut log = String::new();
        for i in 0..35 {
            write!(
                log,
                "\x1b[32m\u{2713} test 模块::计算_{i:03} ... ok ✨\x1b[0m\r\n"
            )
            .unwrap();
        }
        log.push_str("Downloading 10%\rDownloading 50%\rDownloading 100%\r\n");
        log.push_str("error: 找不到模块 `файл` — エラー 🚨\r\n");
        for i in 0..140 {
            write!(
                log,
                "compiling dependency-{i} with café and 日本語 text\r\n"
            )
            .unwrap();
        }
        assert!(log.len() > 6000);
        assert!(log.matches("\r\n").count() > 100);
        let result = condense_output("cargo build", &log, "logs/unicode.txt").expect("condensed");
        assert!(!result.text.contains('\u{1b}'));
        assert!(!result.text.contains('\r'));
        assert!(result.text.contains("Downloading 100%"));
        assert!(!result.text.contains("Downloading 10%"));
        assert!(!result.text.contains("Downloading 50%"));
        assert!(result.text.contains("error: 找不到模块 `файл` — エラー 🚨"));
        assert!(result.text.contains("模块::计算_000 ... ok ✨"));
        assert_eq!(
            condense_output("cargo build", &log, "logs/unicode.txt"),
            Some(result)
        );
    }

    #[test]
    fn returns_none_below_thresholds_or_when_savings_too_small() {
        let short = "line\n".repeat(100);
        assert!(condense_output("cargo test", &short, "r").is_none());

        // > 6000 bytes but only 60 lines.
        let mut sixty = String::new();
        for i in 0..60 {
            writeln!(sixty, "routine line {i:02} {}", "x".repeat(140)).unwrap();
        }
        assert!(sixty.len() > 6000);
        assert_eq!(line_count(&sixty), 60);
        assert!(condense_output("cargo test", &sixty, "r").is_none());

        // 61 lines and > 6000 bytes, but omitted output would save < 3000 bytes.
        let mut narrow = String::new();
        for i in 0..61 {
            let prefix = format!("line {i:02} ");
            let pad = 98usize.saturating_sub(prefix.len());
            writeln!(narrow, "{prefix}{}", "a".repeat(pad)).unwrap();
        }
        // Remove the final newline to keep the size just above 6000.
        let narrow = narrow.trim_end_matches('\n').to_string();
        assert!(narrow.len() > 6000);
        assert_eq!(line_count(&narrow), 61);
        assert!(condense_output("cargo test", &narrow, "r").is_none());

        // Many warnings -> keeping required context exceeds 60% -> None.
        let mut warnings = String::new();
        for i in 0..120 {
            writeln!(warnings, "warning: unused variable `x_{i}` in module").unwrap();
        }
        assert!(condense_output("cargo build", &warnings, "r").is_none());

        // Non-log command is never condensed.
        assert!(condense_output("cat build.log", &cargo_test_log(240), "r").is_none());
    }

    #[test]
    #[ignore = "release-only: cargo test -p kern-context --release -- --ignored --nocapture"]
    fn five_megabyte_log_is_condensed_under_150ms_in_release() {
        let mut log = String::with_capacity(5_400_000);
        let mut i = 0usize;
        while log.len() < 5_000_000 {
            writeln!(
                log,
                "test module::case_{i:06} ... ok (compiled target/debug/deps/kern-abc)"
            )
            .unwrap();
            i += 1;
        }
        assert!(log.len() >= 5_000_000);
        let started = Instant::now();
        let result = condense_output("cargo test", &log, "logs/5mb.txt").expect("condensed");
        let elapsed = started.elapsed();
        println!(
            "condense 5MB: input={} bytes, output={} bytes, kept={}, omitted={}, elapsed={:?}",
            result.original_bytes,
            result.text.len(),
            result.kept_lines,
            result.omitted_lines,
            elapsed
        );
        assert!(
            elapsed < Duration::from_millis(150),
            "condense took {elapsed:?}, expected < 150ms"
        );
    }
}
