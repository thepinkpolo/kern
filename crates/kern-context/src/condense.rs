//! Condense long, successful build/test/install logs for agent consumption.
//!
//! The module is deliberately conservative: anything it is unsure about is left
//! untouched. Its output is information-preserving by construction: only lines
//! matching a closed set of recognised routine progress shapes are eligible for
//! omission, and every other line is kept verbatim. Runs of fewer than five
//! routine lines are kept too.

/// Minimum original output size (bytes) required before condensing.
pub const MIN_OUTPUT_BYTES: usize = 6000;
/// Minimum original line count required before condensing (must be > 60).
pub const MIN_OUTPUT_LINES: usize = 61;
/// Minimum number of consecutive routine lines required to replace a run with a marker.
const OMIT_RUN_MIN: usize = 5;
/// Minimum number of bytes the condensed output must save.
const MIN_BYTES_SAVED: usize = 3000;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SegmentKind {
    Tool,
    Glue,
    Invalid,
}

/// Whether `command` consists solely of build/test/install/lint tools and
/// harmless shell glue, and contains at least one real tool segment.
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
    let mut tools = 0usize;
    for segment in segments {
        match segment_kind(segment.trim()) {
            SegmentKind::Invalid => return false,
            SegmentKind::Glue => {}
            SegmentKind::Tool => tools += 1,
        }
    }
    tools > 0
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

fn segment_kind(segment: &str) -> SegmentKind {
    if segment.is_empty() {
        return SegmentKind::Glue;
    }
    if is_powershell_assignment(segment) {
        return SegmentKind::Glue;
    }
    let Some(tokens) = split_words(segment) else {
        return SegmentKind::Invalid;
    };
    if tokens.is_empty() {
        return SegmentKind::Glue;
    }
    let mut index = 0;
    while index < tokens.len() && is_env_assignment(&tokens[index]) {
        index += 1;
    }
    if index == tokens.len() {
        return SegmentKind::Glue;
    }
    if normalize_command_name(&tokens[index]) == "env" {
        index += 1;
        while index < tokens.len() && is_env_assignment(&tokens[index]) {
            index += 1;
        }
        if index == tokens.len() || tokens[index].starts_with('-') {
            return SegmentKind::Invalid;
        }
    }
    let command = normalize_command_name(&tokens[index]);
    let args = &tokens[index + 1..];
    match command.as_str() {
        "set" => SegmentKind::Invalid,
        "export" => {
            if args.is_empty() || args.iter().any(|arg| arg.starts_with('-')) {
                return SegmentKind::Invalid;
            }
            if args.iter().all(|arg| is_env_assignment(arg)) {
                SegmentKind::Glue
            } else {
                SegmentKind::Invalid
            }
        }
        "cd" | "echo" | "set-location" | "true" | ":" => SegmentKind::Glue,
        "cargo" => tool_kind(
            cargo_is_build_command(args) && !args.iter().any(|arg| is_forbidden_flag(arg)),
        ),
        "npm" | "pnpm" | "yarn" | "bun" => tool_kind(
            node_package_manager_is_build_command(args)
                && !args.iter().any(|arg| is_forbidden_flag(arg)),
        ),
        "npx" => {
            tool_kind(npx_is_build_command(args) && !args.iter().any(|arg| is_forbidden_flag(arg)))
        }
        "pytest" => tool_kind(pytest_args_valid(args)),
        "python" | "python3" | "py" => tool_kind(python_module_is_build_command(args)),
        "go" => tool_kind(
            matches!(first_positional(args), Some("build" | "test" | "vet"))
                && !args.iter().any(|arg| is_forbidden_flag(arg)),
        ),
        "make" => tool_kind(make_command_valid(args)),
        "cmake" => tool_kind(
            args.iter().any(|arg| arg == "--build")
                && !args.iter().any(|arg| is_forbidden_flag(arg)),
        ),
        "mvn" | "mvnw" => tool_kind(maven_command_valid(args)),
        "gradle" | "gradlew" => tool_kind(gradle_command_valid(args)),
        "dotnet" => tool_kind(
            matches!(first_positional(args), Some("build" | "test" | "restore"))
                && !args.iter().any(|arg| is_forbidden_flag(arg)),
        ),
        "docker" => tool_kind(
            docker_is_build_command(args) && !args.iter().any(|arg| is_forbidden_flag(arg)),
        ),
        "docker-compose" => tool_kind(
            matches!(first_positional(args), Some("build" | "pull"))
                && !args.iter().any(|arg| is_forbidden_flag(arg)),
        ),
        "pip" | "pip3" => tool_kind(
            matches!(first_positional(args), Some("install"))
                && !args.iter().any(|arg| is_forbidden_flag(arg)),
        ),
        "uv" => tool_kind(
            matches!(first_positional(args), Some("sync"))
                && !args.iter().any(|arg| is_forbidden_flag(arg)),
        ),
        "poetry" => tool_kind(
            matches!(first_positional(args), Some("install"))
                && !args.iter().any(|arg| is_forbidden_flag(arg)),
        ),
        "bundle" => tool_kind(
            matches!(first_positional(args), Some("install"))
                && !args.iter().any(|arg| is_forbidden_flag(arg)),
        ),
        "composer" => tool_kind(
            matches!(first_positional(args), Some("install"))
                && !args.iter().any(|arg| is_forbidden_flag(arg)),
        ),
        "swift" => tool_kind(
            matches!(first_positional(args), Some("build" | "test"))
                && !args.iter().any(|arg| is_forbidden_flag(arg)),
        ),
        _ => SegmentKind::Invalid,
    }
}

fn tool_kind(valid: bool) -> SegmentKind {
    if valid {
        SegmentKind::Tool
    } else {
        SegmentKind::Invalid
    }
}

fn is_forbidden_flag(token: &str) -> bool {
    if token.is_empty() {
        return false;
    }
    if token.eq_ignore_ascii_case("--showconfig")
        || token.eq_ignore_ascii_case("--print-config")
        || token.eq_ignore_ascii_case("--list-tests")
        || token.eq_ignore_ascii_case("--listtests")
    {
        return true;
    }
    matches!(
        token,
        "--help"
            | "-h"
            | "--version"
            | "-version"
            | "--list"
            | "-l"
            | "--collect-only"
            | "--co"
            | "--dry-run"
            | "--graph"
            | "--tree"
            | "--dependencies"
            | "--dependency"
            | "--nocapture"
            | "--show-output"
            | "-list"
    ) || token.starts_with("--list=")
        || token.starts_with("-list=")
        || token.starts_with("--graph=")
        || token.starts_with("--tree=")
        || token.starts_with("--dependencies=")
        || token.starts_with("--dependency=")
        || token.starts_with("--dependency:")
        || token.starts_with("dependency:")
        || token.starts_with("--dry-run")
}

fn pytest_args_valid(args: &[String]) -> bool {
    if args.iter().any(|arg| is_forbidden_flag(arg)) {
        return false;
    }
    !args.iter().any(|arg| is_pytest_short_s(arg))
}

fn is_pytest_short_s(arg: &str) -> bool {
    let Some(rest) = arg.strip_prefix('-') else {
        return false;
    };
    if rest.is_empty() || rest.starts_with('-') {
        return false;
    }
    rest.chars().all(|c| c.is_ascii_alphabetic()) && rest.contains('s')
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
            let module_index = index + 1;
            return match args.get(module_index).map(String::as_str) {
                Some("pytest") => pytest_args_valid(&args[module_index + 1..]),
                Some("pip") => {
                    matches!(
                        args.get(module_index + 1).map(String::as_str),
                        Some("install")
                    ) && !args.iter().any(|arg| is_forbidden_flag(arg))
                }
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

const ALLOWED_TARGETS: &[&str] = &[
    "all", "build", "compile", "test", "check", "install", "lint", "clean", "verify", "package",
    "assemble",
];

fn is_make_dry_or_print_flag(arg: &str) -> bool {
    if arg.eq_ignore_ascii_case("--just-print") || arg.eq_ignore_ascii_case("--recon") {
        return true;
    }
    let Some(rest) = arg.strip_prefix('-') else {
        return false;
    };
    if rest.is_empty() || rest.starts_with('-') {
        return false;
    }
    rest.chars().any(|c| c == 'n' || c == 'p')
}

fn make_command_valid(args: &[String]) -> bool {
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        if is_forbidden_flag(arg) || is_make_dry_or_print_flag(arg) {
            return false;
        }
        if arg == "--" {
            index += 1;
            continue;
        }
        if arg.starts_with('-') {
            if matches!(arg, "-C" | "-f" | "-I" | "-o" | "-W" | "-j") {
                index += 2;
            } else {
                index += 1;
            }
            continue;
        }
        if arg.contains('=') {
            index += 1;
            continue;
        }
        if !ALLOWED_TARGETS.contains(&arg) {
            return false;
        }
        index += 1;
    }
    true
}

fn maven_command_valid(args: &[String]) -> bool {
    let mut targets = 0usize;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        if is_forbidden_flag(arg) {
            return false;
        }
        if arg == "--" {
            index += 1;
            continue;
        }
        if arg.starts_with('-') {
            if matches!(
                arg,
                "-f" | "--file"
                    | "-s"
                    | "--settings"
                    | "-gs"
                    | "--global-settings"
                    | "-t"
                    | "--toolchains"
                    | "-pl"
                    | "--projects"
                    | "-rf"
                    | "--resume-from"
                    | "-P"
            ) {
                index += 2;
            } else {
                index += 1;
            }
            continue;
        }
        if !ALLOWED_TARGETS.contains(&arg) {
            return false;
        }
        targets += 1;
        index += 1;
    }
    targets > 0
}

fn gradle_command_valid(args: &[String]) -> bool {
    let mut targets = 0usize;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        if is_forbidden_flag(arg) {
            return false;
        }
        if arg == "--" {
            index += 1;
            continue;
        }
        if arg.starts_with('-') {
            if matches!(
                arg,
                "-p" | "--project-dir"
                    | "-b"
                    | "--build-file"
                    | "-c"
                    | "--settings-file"
                    | "-x"
                    | "--exclude-task"
                    | "-P"
                    | "--project-prop"
                    | "--tests"
                    | "--init-script"
                    | "-I"
                    | "--configuration"
            ) {
                index += 2;
            } else {
                index += 1;
            }
            continue;
        }
        if !ALLOWED_TARGETS.contains(&arg) {
            return false;
        }
        targets += 1;
        index += 1;
    }
    targets > 0
}

/// Condense a successful log command's output, or return `None` to leave it
/// untouched.
///
/// Returns `None` for non-log commands, outputs that are not both larger than
/// 6000 bytes and longer than 60 lines, and outputs where condensing would save
/// fewer than 3000 bytes. Only lines matching a strict routine shape are ever
/// omitted; every other line is kept verbatim.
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
    let routine = classify_routine_lines(&lines);
    let omitted = omitted_mask(&routine);

    let mut text = String::with_capacity(stripped.len().min(output.len()));
    let mut kept_lines = 0usize;
    let mut first = true;
    let mut index = 0;
    while index < total_lines {
        if omitted[index] {
            let start = index;
            while index < total_lines && omitted[index] {
                index += 1;
            }
            let count = index - start;
            let marker = format!("[kern: {count} routine lines omitted]");
            append_line(&mut text, &marker, &mut first);
        } else {
            append_line(&mut text, lines[index], &mut first);
            kept_lines += 1;
            index += 1;
        }
    }
    let footer = format!("[kern: full output ({total_lines} lines) saved at {full_log_ref}]");
    append_line(&mut text, &footer, &mut first);

    let original_bytes = output.len();
    if original_bytes.saturating_sub(text.len()) < MIN_BYTES_SAVED {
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

fn classify_routine_lines(lines: &[&str]) -> Vec<bool> {
    let mut flags: Vec<bool> = lines
        .iter()
        .map(|line| !line.trim().is_empty() && is_routine_line(line))
        .collect();
    let total = lines.len();
    let mut previous_routine = vec![false; total];
    let mut last = false;
    for (index, line) in lines.iter().enumerate() {
        if line.trim().is_empty() {
            previous_routine[index] = last;
        } else {
            last = flags[index];
        }
    }
    let mut next_routine = vec![false; total];
    let mut following = false;
    for index in (0..total).rev() {
        if lines[index].trim().is_empty() {
            next_routine[index] = following;
        } else {
            following = flags[index];
        }
    }
    for (index, line) in lines.iter().enumerate() {
        if line.trim().is_empty() {
            flags[index] = previous_routine[index] || next_routine[index];
        }
    }
    flags
}

fn omitted_mask(routine: &[bool]) -> Vec<bool> {
    let mut omitted = vec![false; routine.len()];
    let mut index = 0;
    while index < routine.len() {
        if !routine[index] {
            index += 1;
            continue;
        }
        let start = index;
        while index < routine.len() && routine[index] {
            index += 1;
        }
        if index - start >= OMIT_RUN_MIN {
            for flag in &mut omitted[start..index] {
                *flag = true;
            }
        }
    }
    omitted
}

fn is_routine_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    is_cargo_routine(trimmed)
        || is_pytest_routine(trimmed)
        || is_js_test_routine(trimmed)
        || is_go_test_routine(trimmed)
        || is_package_progress_routine(trimmed)
        || is_docker_routine(trimmed)
        || is_maven_gradle_routine(trimmed)
}

fn is_cargo_routine(trimmed: &str) -> bool {
    if is_cargo_package_line(trimmed) {
        return true;
    }
    if let Some(rest) = trimmed.strip_prefix("running ") {
        if let Some(count) = rest
            .strip_suffix(" tests")
            .or_else(|| rest.strip_suffix(" test"))
        {
            if !count.is_empty() && count.chars().all(|c| c.is_ascii_digit()) {
                return true;
            }
        }
    }
    if let Some(rest) = trimmed.strip_prefix("test ") {
        if rest.trim().is_empty() {
            return false;
        }
        if let Some(path) = rest
            .strip_suffix(" ... ok")
            .or_else(|| rest.strip_suffix(" ... ignored"))
        {
            if !path.trim().is_empty() {
                return true;
            }
        }
    }
    false
}

fn is_cargo_package_line(trimmed: &str) -> bool {
    const VERBS: [&str; 8] = [
        "Compiling",
        "Checking",
        "Fresh",
        "Downloaded",
        "Downloading",
        "Adding",
        "Locking",
        "Updating",
    ];
    let mut payload = None;
    for verb in VERBS {
        if let Some(rest) = trimmed.strip_prefix(verb) {
            if rest.chars().next().is_some_and(|c| c.is_whitespace()) {
                payload = Some(rest.trim_start());
                break;
            }
        }
    }
    let Some(payload) = payload else {
        return false;
    };
    let mut parts = payload.splitn(2, |c: char| c.is_whitespace());
    let Some(name) = parts.next() else {
        return false;
    };
    if name.is_empty() {
        return false;
    }
    let Some(tail) = parts.next() else {
        return false;
    };
    let tail = tail.trim_start();
    if tail.is_empty() {
        return false;
    }
    let (version, after) = match tail.find(|c: char| c.is_whitespace()) {
        Some(position) => (&tail[..position], tail[position..].trim()),
        None => (tail, ""),
    };
    if !is_version_token(version) {
        return false;
    }
    after.is_empty() || (after.starts_with('(') && after.ends_with(')'))
}

fn is_version_token(token: &str) -> bool {
    let mut chars = token.chars();
    if chars.next() != Some('v') || !chars.next().is_some_and(|c| c.is_ascii_digit()) {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+' | '_'))
}

fn strip_percent_bracket(line: &str) -> Option<&str> {
    let trimmed = line.trim_end();
    let close = trimmed.strip_suffix(']')?;
    let open = close.rfind('[')?;
    let before = &close[..open];
    if !before.ends_with(' ') {
        return None;
    }
    let inner = close[open + 1..].trim();
    let digits = inner.strip_suffix('%')?;
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(before.trim_end())
}

fn is_pytest_routine(trimmed: &str) -> bool {
    is_pytest_verbose_passed(trimmed) || is_pytest_dots_line(trimmed)
}

fn is_pytest_verbose_passed(trimmed: &str) -> bool {
    let core = strip_percent_bracket(trimmed).unwrap_or_else(|| trimmed.trim_end());
    let Some(prefix) = core.strip_suffix(" PASSED") else {
        return false;
    };
    if prefix.is_empty()
        || prefix.chars().next().is_some_and(|c| c.is_whitespace())
        || prefix.chars().last().is_some_and(|c| c.is_whitespace())
    {
        return false;
    }
    let Some((path, test)) = prefix.split_once("::") else {
        return false;
    };
    !path.is_empty() && !test.is_empty()
}

fn is_pytest_dots_line(trimmed: &str) -> bool {
    let Some(core) = strip_percent_bracket(trimmed) else {
        return false;
    };
    let mut parts = core.split_whitespace();
    let Some(path) = parts.next() else {
        return false;
    };
    let Some(dots) = parts.next() else {
        return false;
    };
    if parts.next().is_some() {
        return false;
    }
    path.ends_with(".py") && !dots.is_empty() && dots.chars().all(|c| c == '.')
}

fn is_js_test_routine(trimmed: &str) -> bool {
    for marker in ["\u{2713}", "\u{2714}", "\u{221a}"] {
        if let Some(rest) = trimmed.strip_prefix(marker) {
            return !rest.trim().is_empty();
        }
    }
    if let Some(rest) = trimmed.strip_prefix("PASS ") {
        return !rest.trim().is_empty();
    }
    false
}

fn is_go_test_routine(trimmed: &str) -> bool {
    if trimmed.starts_with("--- PASS:") {
        return true;
    }
    for prefix in ["=== RUN", "=== PAUSE", "=== CONT"] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            if rest.is_empty() || rest.chars().next().is_some_and(|c| c.is_whitespace()) {
                return true;
            }
        }
    }
    let Some(rest) = trimmed.strip_prefix("ok") else {
        return false;
    };
    if !rest.chars().next().is_some_and(|c| c.is_whitespace()) {
        return false;
    }
    let mut parts = rest.split_whitespace();
    let Some(package) = parts.next() else {
        return false;
    };
    let Some(duration) = parts.next() else {
        return false;
    };
    if parts.next().is_some() || package.is_empty() {
        return false;
    }
    duration == "(cached)" || is_go_duration(duration)
}

fn is_go_duration(token: &str) -> bool {
    let Some(body) = token.strip_suffix('s') else {
        return false;
    };
    !body.is_empty() && body.chars().all(|c| c.is_ascii_digit() || c == '.')
}

fn is_package_progress_routine(trimmed: &str) -> bool {
    if let Some(rest) = trimmed.strip_prefix("Progress: resolved ") {
        if rest.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return true;
        }
    }
    if let Some(rest) = trimmed.strip_prefix("Collecting ") {
        if !rest.trim().is_empty() {
            return true;
        }
    }
    if let Some(rest) = trimmed.strip_prefix("Requirement already satisfied:") {
        if !rest.trim().is_empty() {
            return true;
        }
    }
    if let Some(rest) = trimmed.strip_prefix("Using cached ") {
        if !rest.trim().is_empty() {
            return true;
        }
    }
    is_pip_download_line(trimmed) || is_progress_bar_line(trimmed)
}

fn is_pip_download_line(trimmed: &str) -> bool {
    let Some(rest) = trimmed.strip_prefix("Downloading ") else {
        return false;
    };
    let rest = rest.trim();
    let Some(open) = rest.rfind(" (") else {
        return false;
    };
    let name = rest[..open].trim();
    let Some(size) = rest[open + 2..].strip_suffix(')') else {
        return false;
    };
    !name.is_empty() && is_size_token(size.trim())
}

fn is_size_token(token: &str) -> bool {
    let Some(space) = token.find(|c: char| c.is_whitespace()) else {
        return false;
    };
    let number = &token[..space];
    let unit = token[space..].trim();
    !number.is_empty()
        && number
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == ',')
        && number.chars().any(|c| c.is_ascii_digit())
        && matches!(
            unit,
            "B" | "kB" | "KB" | "kb" | "MB" | "GB" | "TB" | "KiB" | "MiB" | "GiB" | "TiB" | "bytes"
        )
}

fn is_progress_bar_line(trimmed: &str) -> bool {
    const GLYPHS: [char; 24] = [
        '\u{2501}', '\u{2588}', '\u{2591}', '\u{2592}', '\u{258f}', '\u{258e}', '\u{258d}',
        '\u{258c}', '\u{258b}', '\u{258a}', '\u{2589}', '\u{2590}', '\u{2581}', '\u{2582}',
        '\u{2583}', '\u{2584}', '\u{25b0}', '\u{25b1}', '\u{25cf}', '\u{25cb}', '\u{25a0}',
        '\u{25a1}', '\u{2585}', '\u{2586}',
    ];
    if !trimmed.chars().any(|c| GLYPHS.contains(&c)) {
        return false;
    }
    let mut word = String::new();
    for ch in trimmed.chars() {
        if ch.is_ascii_alphabetic() || (ch == '/' && !word.is_empty()) {
            word.push(ch);
        } else if !word.is_empty() {
            if !is_progress_word(&word) {
                return false;
            }
            word.clear();
        }
    }
    word.is_empty() || is_progress_word(&word)
}

fn is_progress_word(word: &str) -> bool {
    matches!(
        word,
        "B" | "kB"
            | "KB"
            | "MB"
            | "GB"
            | "TB"
            | "KiB"
            | "MiB"
            | "GiB"
            | "B/s"
            | "kB/s"
            | "KB/s"
            | "MB/s"
            | "GB/s"
            | "KiB/s"
            | "MiB/s"
            | "GiB/s"
            | "it"
            | "it/s"
            | "s"
            | "ms"
            | "ETA"
            | "eta"
    )
}

fn is_docker_routine(trimmed: &str) -> bool {
    is_docker_layer_line(trimmed) || is_buildkit_line(trimmed)
}

fn is_docker_layer_line(trimmed: &str) -> bool {
    let Some((id, rest)) = trimmed.split_once(": ") else {
        return false;
    };
    if !(4..=64).contains(&id.len()) || !id.chars().all(|c| c.is_ascii_hexdigit()) {
        return false;
    }
    match rest {
        "Pulling fs layer" | "Waiting" | "Verifying Checksum" | "Download complete"
        | "Pull complete" | "Already exists" => true,
        _ => {
            if let Some(suffix) = rest
                .strip_prefix("Downloading")
                .or_else(|| rest.strip_prefix("Extracting"))
            {
                suffix.is_empty()
                    || (suffix.chars().next().is_some_and(|c| c.is_whitespace())
                        && is_docker_progress(suffix.trim()))
            } else {
                false
            }
        }
    }
}

fn is_docker_progress(text: &str) -> bool {
    !text.is_empty()
        && text.chars().all(|c| {
            c.is_ascii_digit()
                || matches!(
                    c,
                    '[' | ']'
                        | '='
                        | '>'
                        | '<'
                        | ' '
                        | '.'
                        | '/'
                        | '%'
                        | '?'
                        | ':'
                        | 'k'
                        | 'M'
                        | 'G'
                        | 'T'
                        | 'B'
                        | 'i'
                        | 's'
                )
        })
}

fn is_buildkit_line(trimmed: &str) -> bool {
    let Some(rest) = trimmed.strip_prefix('#') else {
        return false;
    };
    let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        return false;
    }
    let after = &rest[digits..];
    if let Some(inner) = after.strip_prefix(" [internal]") {
        return inner.is_empty() || inner.starts_with(' ');
    }
    if let Some(hash) = after.strip_prefix(" sha256:") {
        let hash = hash.trim_end();
        return hash.ends_with(" done")
            && hash.len() > 5
            && !hash[..hash.len() - 5].trim().is_empty();
    }
    if let Some(done) = after.strip_prefix(" DONE ") {
        return is_seconds_duration(done.trim());
    }
    after == " CACHED"
}

fn is_seconds_duration(token: &str) -> bool {
    let Some(body) = token.strip_suffix('s') else {
        return false;
    };
    !body.is_empty()
        && body.chars().any(|c| c.is_ascii_digit())
        && body.chars().all(|c| c.is_ascii_digit() || c == '.')
        && body.chars().filter(|c| *c == '.').count() <= 1
}

fn is_maven_gradle_routine(trimmed: &str) -> bool {
    if let Some(rest) = trimmed
        .strip_prefix("[INFO] Downloading from ")
        .or_else(|| trimmed.strip_prefix("[INFO] Downloaded from "))
    {
        if !rest.trim().is_empty() {
            return true;
        }
    }
    is_gradle_task_line(trimmed)
}

fn is_gradle_task_line(trimmed: &str) -> bool {
    let Some(rest) = trimmed.strip_prefix("> Task ") else {
        return false;
    };
    let rest = rest.trim_end();
    let Some(space) = rest.rfind(|c: char| c.is_whitespace()) else {
        return false;
    };
    let task = rest[..space].trim_end();
    let status = &rest[space + 1..];
    task.starts_with(':')
        && task.len() > 1
        && !task.chars().any(|c| c.is_whitespace())
        && matches!(status, "UP-TO-DATE" | "FROM-CACHE" | "NO-SOURCE")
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
        writeln!(out, "   Doc-tests kern").unwrap();
        writeln!(
            out,
            "test result: ok. {test_count} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.42s"
        )
        .unwrap();
        out
    }

    fn npm_progress_log() -> String {
        let mut out = String::new();
        writeln!(
            out,
            "npm warn deprecated inflight@1.0.6: This module is not supported"
        )
        .unwrap();
        for i in 0..220 {
            writeln!(
                out,
                "Progress: resolved {i}, reused {i}, downloaded 0, added 0"
            )
            .unwrap();
        }
        writeln!(out, "added 523 packages, and audited 524 packages in 8s").unwrap();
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
        writeln!(out, "   Duration  4.21s").unwrap();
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
        for i in 0..120 {
            writeln!(out, "#{i} [internal] load build definition from Dockerfile").unwrap();
        }
        for i in 0..60 {
            writeln!(out, "#{i} DONE 0.1s").unwrap();
        }
        for i in 0..30 {
            writeln!(
                out,
                "{:012x}: Pulling fs layer",
                0xa1b2_c3d4_0000u64 + i as u64
            )
            .unwrap();
        }
        writeln!(out, " => [8/8] RUN cargo build --release").unwrap();
        writeln!(out, " => => writing image sha256:abc123").unwrap();
        writeln!(out, "BUILD SUCCESSFUL in 12.3s").unwrap();
        out
    }

    fn long_routine_line(i: usize) -> String {
        format!("test module::case_with_a_reasonably_long_name_{i:03} ... ok")
    }

    fn list_lines(text: &str) -> Vec<&str> {
        text.lines().collect()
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
            "cargo test -v",
            "cargo build --verbose",
            "cargo test -p kern-context",
            "cd crates/kern-context && cargo test",
            "export RUST_BACKTRACE=1; cargo test",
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
            "npx tsc --noEmit --listFiles",
            "npx vitest run",
            "npx jest --ci",
            "npx eslint .",
            "npx playwright test",
            "npx -y vitest run",
            "pytest -q",
            "pytest -v",
            "pytest --verbose",
            "pytest -p no:cacheprovider",
            "python -m pytest tests/",
            "python3 -m pytest -v",
            "python -m pip install -e .",
            "go build ./...",
            "go test ./...",
            "go test -v ./...",
            "go vet ./...",
            "make",
            "make -j4",
            "make all",
            "make build",
            "make compile",
            "make test",
            "make check",
            "make install",
            "make lint",
            "make clean",
            "make verify",
            "make package",
            "make assemble",
            "make clean build",
            "cmake --build build --config Release",
            "mvn -q test",
            "mvn clean package",
            "mvn -DskipTests install",
            "gradle test",
            "gradle clean build --info",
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
            "cargo tree",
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
            "npm ls",
            "npm list",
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
            "pytest | Select-String error",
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
    fn command_table_glue_requires_a_real_tool() {
        let glue_only = [
            "set",
            "set -euo pipefail",
            "set -euo pipefail && cargo test",
            "export",
            "export -p",
            "export FOO",
            "export FOO=bar",
            "env",
            "env FOO=bar",
            "env CI=true",
            "echo hi",
            "echo",
            "cd /tmp",
            "true",
            ":",
            "$env:RUST_LOG = 'debug'",
            "$ErrorActionPreference = 'Stop'",
            "Set-Location C:\\repo",
            "FOO=bar BAZ=baz",
        ];
        for command in glue_only {
            assert!(
                !is_log_command(command),
                "expected non-log glue: {command:?}"
            );
        }

        let glue_with_tool = [
            "cd /tmp && cargo test",
            "export RUST_BACKTRACE=1 && cargo test",
            "echo starting && cargo build",
            "env CI=true npm install",
            "FOO=bar cargo test",
            "$ErrorActionPreference = 'Stop'; npm test",
        ];
        for command in glue_with_tool {
            assert!(is_log_command(command), "expected log command: {command:?}");
        }
    }

    #[test]
    fn command_table_rejects_information_and_dry_run_modes() {
        let negatives = [
            "cargo test --help",
            "cargo test -h",
            "cargo --version",
            "cargo test --list",
            "cargo test -l",
            "cargo test -- --list",
            "cargo test -- --nocapture",
            "cargo test -- --show-output",
            "cargo test --dry-run",
            "go test -list .",
            "go test -list=TestFoo",
            "pytest --collect-only",
            "pytest --co",
            "pytest -s",
            "pytest -q -s",
            "pytest --version",
            "pytest -l",
            "npx tsc --help",
            "npx jest --showConfig",
            "npx jest --print-config",
            "npx vitest --dry-run",
            "npm test -- --list",
            "npm test -- --dry-run",
            "pip install --dry-run -r requirements.txt",
            "python -m pytest --collect-only",
            "python -m pytest -s",
            "dotnet test --list-tests",
            "make -n",
            "make -p",
            "make -pn",
            "make -n build",
            "make --dry-run",
            "mvn dependency:tree",
            "mvn org.apache.maven.plugins:maven-dependency-plugin:tree",
            "gradle dependencies",
            "gradle tree",
            "gradle -q dependencies",
            "mvn --help",
            "gradle --version",
        ];
        for command in negatives {
            assert!(
                !is_log_command(command),
                "expected non-log mode: {command:?}"
            );
        }

        let positives = [
            "cargo test -v",
            "cargo test --verbose",
            "pytest -v",
            "pytest --verbose",
            "pytest -w",
            "go test -v ./...",
            "npx jest --verbose",
        ];
        for command in positives {
            assert!(
                is_log_command(command),
                "expected verbosity flag to stay allowed: {command:?}"
            );
        }
    }

    #[test]
    fn command_table_restricts_make_maven_gradle_targets() {
        let positives = [
            "make",
            "make -j4",
            "make all",
            "make build",
            "make compile",
            "make test",
            "make check",
            "make install",
            "make lint",
            "make clean",
            "make verify",
            "make package",
            "make assemble",
            "make clean build test",
            "make CC=clang build",
            "make -C subdir test",
            "mvn test",
            "mvn clean install",
            "mvn -q -DskipTests package",
            "mvn -f pom.xml verify",
            "mvn -Pci test",
            "gradle build",
            "gradle clean test",
            "gradle assemble --offline",
            "gradle test --tests com.example.FooTest",
            "gradle -p sub build",
            "./gradlew test",
            "./mvnw package",
        ];
        for command in positives {
            assert!(is_log_command(command), "expected log command: {command:?}");
        }

        let negatives = [
            "make deploy",
            "make install deploy",
            "make test-integration",
            "mvn deploy",
            "mvn clean install:install-file",
            "mvn",
            "gradle",
            "gradle publish",
            "gradle :app:build",
            "gradle checkstyleMain",
        ];
        for command in negatives {
            assert!(
                !is_log_command(command),
                "expected non-allowlisted target: {command:?}"
            );
        }
    }

    #[test]
    fn routine_shape_table() {
        let routine = [
            "Compiling serde v1.0.200",
            "   Checking kern-core v0.2.0 (/repo/crates/kern-core)",
            "Fresh kern-storage v0.2.0",
            "Downloaded regex v1.10.4",
            "Downloading tokio v1.38.0",
            "Adding anyhow v1.0.86 (update)",
            "Locking syn v2.0.60",
            "Updating libc v0.2.155",
            "test module::case_one ... ok",
            "test parses_error ... ok",
            "test module::case_two ... ignored",
            "running 42 tests",
            "running 1 test",
            "tests/test_foo.py::test_bar PASSED [ 12%]",
            "tests/test_foo.py::TestClass::test_bar PASSED [100%]",
            "tests/test_foo.py ....... [ 12%]",
            "tests/test_foo.py ...                               [100%]",
            "\u{2713} tests/unit/foo.test.ts (2 tests) 3ms",
            "\u{2714} saves the user",
            "\u{221a} adds an item (5 ms)",
            "PASS  tests/foo.test.ts",
            "PASS tests/foo.test.ts (1.2 s)",
            "--- PASS: TestSomething (0.00s)",
            "=== RUN   TestSomething",
            "=== PAUSE TestSomething",
            "=== CONT  TestSomething",
            "ok  example.com/pkg 0.123s",
            "ok  example.com/pkg (cached)",
            "Progress: resolved 12, reused 10, downloaded 2, added 2",
            "Collecting requests==2.31.0",
            "Requirement already satisfied: idna in /usr/lib/python3.12",
            "Using cached foo-1.0-py3-none-any.whl (12 kB)",
            "Downloading foo-1.0-py3-none-any.whl (12 kB)",
            "\u{2501}\u{2501}\u{2501}\u{2501}\u{2501} 12.3/12.3 kB 1.2 MB/s 0:00:00",
            "\u{2588}\u{2588}\u{2588}\u{2588}\u{2588}\u{2588}\u{2588}\u{2588} 100% 12/12 [00:01<00:00, 10.2it/s]",
            "a1b2c3d4e5f6: Pulling fs layer",
            "a1b2c3d4e5f6: Waiting",
            "a1b2c3d4e5f6: Downloading [====>  ] 1.2MB/3.4MB",
            "a1b2c3d4e5f6: Verifying Checksum",
            "a1b2c3d4e5f6: Download complete",
            "a1b2c3d4e5f6: Extracting [===>   ] 1MB/4MB",
            "a1b2c3d4e5f6: Pull complete",
            "a1b2c3d4e5f6: Already exists",
            "#1 [internal] load build definition from Dockerfile",
            "#2 [internal] load metadata for docker.io/library/rust:1.89",
            "#3 sha256:abcdef123456 done",
            "#4 DONE 0.1s",
            "#5 CACHED",
            "[INFO] Downloading from central: https://repo.example/a.jar",
            "[INFO] Downloaded from central: https://repo.example/a.jar",
            "> Task :compileJava UP-TO-DATE",
            "> Task :test FROM-CACHE",
            "> Task :processResources NO-SOURCE",
        ];
        for line in routine {
            assert!(is_routine_line(line), "expected routine shape: {line:?}");
        }

        let kept = [
            "Compiling without version",
            "Compiling error v",
            "Running unittests src/lib.rs (target/debug/deps/kern)",
            "Doc-tests kern",
            "test result: ok. 240 passed; 0 failed",
            "test module::case_one ... FAILED",
            "tests/test_foo.py::test_bar FAILED [ 12%]",
            "tests/test_foo.py x [ 12%]",
            "tests/test_foo.py ....... [ abc%]",
            "\u{2717} saves the user",
            "PASS",
            "--- FAIL: TestSomething (0.00s)",
            "FAIL example.com/pkg 0.123s",
            "ok  example.com/pkg not-a-time",
            "npm ERR! code E404",
            "Downloading 100%",
            "a1b2c3d4e5f6: Downloading error",
            "a1b2c3d4e5f6: ERROR",
            "#1 [internal error] foo",
            "#1 error: nope",
            "#1 DONE fast",
            "[INFO] something else",
            "> Task :test FAILED",
            "> Task compileJava UP-TO-DATE",
            "BUILD FAILED",
            "warning: unused variable `x`",
            "AssertionError: x",
            "TypeError:",
            "left: 3",
            "right: 4",
            "IllegalStateException",
            "Traceback",
            "1) saves the user",
            "HATA: bağlantı yok",
            "https://preview.example/x",
            "Generated token: abc",
            "Segmentation fault",
            "ECONNREFUSED",
            "fatal: x",
        ];
        for line in kept {
            assert!(
                !is_routine_line(line),
                "expected line to be preserved: {line:?}"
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
        // Non-routine lines are all retained.
        assert!(result.text.contains("test result: ok. 240 passed"));
        assert!(result.text.contains("Finished `test` profile"));
        assert!(result.text.contains("Running unittests src\\lib.rs"));
        assert!(result.text.contains("Doc-tests kern"));
        assert!(result.text.contains("[kern: "));
        assert!(result
            .text
            .lines()
            .any(|line| line.starts_with("[kern: ") && line.ends_with(" routine lines omitted]")));
        let expected_footer =
            format!("[kern: full output ({total} lines) saved at logs/cargo-test.txt]");
        assert_eq!(
            list_lines(&result.text).last().copied(),
            Some(expected_footer.as_str())
        );
        assert_eq!(
            condense_output("cargo test", &log, "logs/cargo-test.txt"),
            Some(result)
        );
    }

    #[test]
    fn condenses_npm_vitest_pytest_and_docker_logs() {
        let cases = [
            ("npm install", npm_progress_log(), "npm install"),
            ("npx vitest run", vitest_log(), "npx vitest run"),
            ("pytest", pytest_log(), "pytest"),
            ("docker build", docker_build_log(), "docker build -t app ."),
        ];
        for (label, log, command) in cases {
            assert!(log.len() > 6000, "{label} log too small: {}", log.len());
            assert!(line_count(&log) > 60, "{label} log too short");
            let result = condense_output(command, &log, "logs/out.txt")
                .unwrap_or_else(|| panic!("{label} was not condensed"));
            assert!(result.text.len() < log.len(), "{label} did not shrink");
            assert!(log.len() - result.text.len() >= 3000, "{label} savings");
            let in_lines: Vec<&str> = log.lines().collect();
            let total = in_lines.len();
            assert_eq!(result.kept_lines + result.omitted_lines, total, "{label}");
            assert!(
                result.text.ends_with(&format!(
                    "[kern: full output ({total} lines) saved at logs/out.txt]"
                )),
                "{label} footer"
            );
        }

        let npm = condense_output("npm install", &npm_progress_log(), "r").unwrap();
        assert!(npm.text.contains("npm warn deprecated"));
        assert!(npm.text.contains("found 0 vulnerabilities"));
        let vitest = condense_output("npx vitest run", &vitest_log(), "r").unwrap();
        assert!(vitest.text.contains("Tests  300 passed (300)"));
        assert!(vitest.text.contains("All files |   91.20"));
        let pytest = condense_output("pytest", &pytest_log(), "r").unwrap();
        assert!(pytest.text.contains("240 passed in 2.34s"));
        assert!(pytest.text.contains("test session starts"));
        let docker = condense_output("docker build .", &docker_build_log(), "r").unwrap();
        assert!(docker.text.contains("BUILD SUCCESSFUL in 12.3s"));
        assert!(docker.text.contains("RUN cargo build --release"));

        // tsc --listFiles output has no recognised routine shape, so it is
        // preserved untouched instead of guessing.
        let mut tsc = String::new();
        for i in 0..160 {
            writeln!(tsc, "C:/repo/src/features/feature_{i:03}/module.ts").unwrap();
        }
        assert!(tsc.len() > 6000);
        assert!(condense_output("npx tsc --noEmit --listFiles", &tsc, "r").is_none());
    }

    #[test]
    fn short_routine_runs_are_kept_and_long_runs_use_markers() {
        let mut log = String::new();
        for i in 0..4 {
            writeln!(log, "test short_{i} ... ok").unwrap();
        }
        writeln!(log, "custom separator line").unwrap();
        for i in 0..5 {
            writeln!(log, "test long_{i} ... ok").unwrap();
        }
        writeln!(log, "custom tail line").unwrap();
        for i in 0..120 {
            writeln!(log, "{}", long_routine_line(i)).unwrap();
        }
        assert!(log.len() > 6000);
        let result = condense_output("cargo test", &log, "logs/r.txt").expect("condensed");
        let out = list_lines(&result.text);
        for i in 0..4 {
            let expected = format!("test short_{i} ... ok");
            assert!(out.contains(&expected.as_str()));
        }
        for i in 0..5 {
            let expected = format!("test long_{i} ... ok");
            assert!(!out.contains(&expected.as_str()));
        }
        assert!(out.contains(&"[kern: 5 routine lines omitted]"));
        assert!(out.contains(&"[kern: 120 routine lines omitted]"));
        assert!(out.contains(&"custom separator line"));
        assert!(out.contains(&"custom tail line"));
        assert_eq!(result.omitted_lines, 125);
    }

    #[test]
    fn reviewer_examples_survive_inside_routine_lines() {
        let examples = [
            "AssertionError: x",
            "TypeError:",
            "npm ERR! code",
            "left: 3",
            "right: 4",
            "IllegalStateException",
            "Traceback",
            "\u{2717} saves",
            "1) saves the user",
            "HATA: bağlantı yok",
            "https://preview.example/x",
            "Generated token: abc",
            "Segmentation fault",
            "ECONNREFUSED",
            "fatal: x",
        ];
        for example in examples {
            let mut log = String::new();
            for i in 0..100 {
                writeln!(log, "{}", long_routine_line(i)).unwrap();
            }
            writeln!(log, "{example}").unwrap();
            for i in 100..200 {
                writeln!(log, "{}", long_routine_line(i)).unwrap();
            }
            assert!(log.len() > 6000);
            let result = condense_output("cargo test", &log, "logs/e.txt")
                .unwrap_or_else(|| panic!("not condensed for {example:?}"));
            assert!(
                list_lines(&result.text).contains(&example),
                "missing example line: {example:?}"
            );
            assert!(
                result.text.contains("[kern: 100 routine lines omitted]"),
                "expected omitted runs around {example:?}"
            );
        }
    }

    #[test]
    fn rust_panic_and_long_diff_are_kept_verbatim() {
        let mut block = String::new();
        writeln!(block, "failures:").unwrap();
        writeln!(block, "---- module::case_mid stdout ----").unwrap();
        writeln!(
            block,
            "thread 'module::case_mid' panicked at src/lib.rs:42:5:"
        )
        .unwrap();
        writeln!(block, "assertion `left == right` failed").unwrap();
        writeln!(block, "  left: 1").unwrap();
        writeln!(block, "  right: 2").unwrap();
        writeln!(block, "diff --git a/src/lib.rs b/src/lib.rs").unwrap();
        for i in 0..20 {
            writeln!(block, "- old line {i}").unwrap();
            writeln!(block, "+ new line {i}").unwrap();
        }
        writeln!(
            block,
            "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace"
        )
        .unwrap();

        let mut log = String::new();
        for i in 0..120 {
            writeln!(log, "{}", long_routine_line(i)).unwrap();
        }
        log.push_str(&block);
        for i in 120..240 {
            writeln!(log, "{}", long_routine_line(i)).unwrap();
        }
        assert!(log.len() > 6000);
        let result = condense_output("cargo test", &log, "logs/panic.txt").expect("condensed");
        assert!(
            result.text.contains(block.trim_end()),
            "panic block was not preserved verbatim"
        );
    }

    #[test]
    fn embedded_failure_in_middle_is_kept_and_unmatched_words_survive() {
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
        writeln!(log, "arbitrary line after failure 1").unwrap();
        writeln!(log, "arbitrary line after failure 2").unwrap();
        writeln!(log, "arbitrary line after failure 3").unwrap();
        for i in 0..120 {
            writeln!(log, "test module::tail_{i:03} ... ok").unwrap();
        }
        writeln!(log, "test result: FAILED. 239 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.50s").unwrap();
        let result = condense_output("cargo test", &log, "logs/fail.txt").expect("condensed");
        let out = list_lines(&result.text);
        let expected_present = [
            "failures:",
            "---- module::case_mid stdout ----",
            "thread 'module::case_mid' panicked at src/lib.rs:42:5:",
            "assertion `left == right` failed",
            "  left: 1",
            "  right: 2",
            "stack backtrace line one",
            "stack backtrace line two",
            "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace",
            "arbitrary line after failure 1",
            "arbitrary line after failure 2",
            "arbitrary line after failure 3",
        ];
        for expected in expected_present {
            assert!(
                out.contains(&expected),
                "missing preserved line: {expected}"
            );
        }
        assert!(result
            .text
            .contains("test result: FAILED. 239 passed; 1 failed"));
    }

    #[test]
    fn arbitrary_non_routine_lines_survive_in_order() {
        let vocabulary = [
            "AssertionError: x",
            "TypeError:",
            "npm ERR! code",
            "left: 3",
            "right: 4",
            "IllegalStateException",
            "Traceback",
            "\u{2717} saves",
            "1) saves the user",
            "HATA: bağlantı yok",
            "https://preview.example/x",
            "Generated token: abc",
            "Segmentation fault",
            "ECONNREFUSED",
            "fatal: x",
            "warning: unused variable",
            "note: built in 3s",
            "PASSED but not a test runner line",
            "custom output with café 日本語",
        ];
        for seed in 0..8usize {
            let mut log = String::new();
            let mut expected = Vec::new();
            for block in 0..40usize {
                for r in 0..8 {
                    let i = block * 8 + r;
                    writeln!(log, "{}", long_routine_line(seed * 1000 + i)).unwrap();
                }
                for j in 0..3 {
                    let index = (seed * 37 + block * 11 + j * 5) % vocabulary.len();
                    let line = format!("random-{seed}-{block}-{j}: {}", vocabulary[index]);
                    writeln!(log, "{line}").unwrap();
                    expected.push(line);
                }
            }
            assert!(log.len() > 6000);
            let result = condense_output("cargo test", &log, "logs/prop.txt")
                .unwrap_or_else(|| panic!("seed {seed} not condensed"));
            let output_lines = list_lines(&result.text);
            let mut cursor = 0usize;
            for line in &expected {
                let position = output_lines[cursor..]
                    .iter()
                    .position(|candidate| candidate == line)
                    .unwrap_or_else(|| panic!("seed {seed} missing line: {line}"));
                cursor += position + 1;
            }
        }
    }

    #[test]
    fn zero_counts_are_not_dropped_or_special_cased() {
        let mut log = String::new();
        for i in 0..220 {
            if i == 110 {
                writeln!(log, "found 0 vulnerabilities and 0 errors, 0 warnings").unwrap();
            } else {
                writeln!(
                    log,
                    "Progress: resolved {i}, reused {i}, downloaded 0, added 0"
                )
                .unwrap();
            }
        }
        let result = condense_output("npm install", &log, "logs/z.txt").expect("condensed");
        assert!(result
            .text
            .contains("found 0 vulnerabilities and 0 errors, 0 warnings"));
    }

    #[test]
    fn total_kept_size_does_not_veto_condensing() {
        // More than 60% of the original bytes remain, but routine lines still
        // save at least 3000 bytes.
        let mut log = String::new();
        for i in 0..70 {
            writeln!(log, "important custom line {i:03} {}", "x".repeat(70)).unwrap();
        }
        let routine_offset = 20_000usize;
        for i in 0..120 {
            writeln!(log, "test module::case_{} ... ok", routine_offset + i).unwrap();
        }
        assert!(log.len() > 6000);
        let result = condense_output("cargo test", &log, "logs/kept.txt").expect("condensed");
        assert!(result.text.len() * 100 > log.len() * 60);
        assert!(log.len() - result.text.len() >= 3000);
        for i in 0..70 {
            let expected = format!("important custom line {i:03} {}", "x".repeat(70));
            assert!(list_lines(&result.text).contains(&expected.as_str()));
        }
    }

    #[test]
    fn strips_ansi_collapses_cr_progress_and_handles_crlf_and_unicode() {
        let mut log = String::new();
        for i in 0..140 {
            write!(
                log,
                "\x1b[32m\u{2713} test 模块::计算_{i:03}.test.ts ... ok ✨\x1b[0m\r\n"
            )
            .unwrap();
        }
        log.push_str("Downloading 10%\rDownloading 50%\rDownloading 100%\r\n");
        log.push_str("error: 找不到模块 `файл` — エラー 🚨\r\n");
        for i in 0..40 {
            write!(
                log,
                "log: compiling dependency-{i} with café and 日本語 text\r\n"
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
        assert!(result
            .text
            .contains("log: compiling dependency-0 with café and 日本語 text"));
        assert!(!result
            .text
            .contains("test 模块::计算_000.test.ts ... ok ✨"));
        assert!(result.text.contains("[kern: 140 routine lines omitted]"));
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
            writeln!(sixty, "test routine_line_{i:02}_{} ... ok", "x".repeat(80)).unwrap();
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
        let narrow = narrow.trim_end_matches('\n').to_string();
        assert!(narrow.len() > 6000);
        assert_eq!(line_count(&narrow), 61);
        assert!(condense_output("cargo test", &narrow, "r").is_none());

        // Non-routine lines are never omitted, however alarming they look.
        let mut custom = String::new();
        for i in 0..120 {
            writeln!(custom, "warning: unused variable `x_{i}` in module").unwrap();
        }
        assert!(condense_output("cargo build", &custom, "r").is_none());

        // ... but routine lines with alarming words are routine.
        let mut alarming_routine = String::new();
        for i in 0..120 {
            writeln!(
                alarming_routine,
                "test parses_error_{i:03}_{} ... ok",
                "x".repeat(40)
            )
            .unwrap();
        }
        let result = condense_output("cargo test", &alarming_routine, "r").expect("condensed");
        assert!(!result.text.contains("parses_error"));
        assert!(result.text.contains("[kern: 120 routine lines omitted]"));

        // Non-log command is never condensed.
        assert!(condense_output("cat build.log", &cargo_test_log(240), "r").is_none());
    }

    #[test]
    fn realistic_log_samples_save_space() {
        let samples = [
            ("cargo test", cargo_test_log(300)),
            ("npm install", npm_progress_log()),
            ("pytest", pytest_log()),
            ("docker build .", docker_build_log()),
        ];
        for (command, log) in samples {
            let result = condense_output(command, &log, "logs/sample.txt")
                .unwrap_or_else(|| panic!("{command} sample was not condensed"));
            let saved = result.original_bytes - result.text.len();
            let percent = (saved as u128 * 100) / result.original_bytes as u128;
            println!(
                "{command}: {} -> {} bytes ({}% saved), kept {} omitted {}",
                result.original_bytes,
                result.text.len(),
                percent,
                result.kept_lines,
                result.omitted_lines
            );
            assert!(saved >= 3000, "{command} sample did not save 3000 bytes");
        }
    }

    #[test]
    #[ignore = "release-only: cargo test -p kern-context --release -- --ignored --nocapture"]
    fn five_megabyte_log_is_condensed_under_150ms_in_release() {
        let mut log = String::with_capacity(5_400_000);
        let mut i = 0usize;
        while log.len() < 5_000_000 {
            writeln!(log, "test module::case_{i:06} ... ok").unwrap();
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
