//! Best-effort extraction of filesystem paths that a shell command writes or
//! deletes, used to enforce `protected_paths` for command actions.
//!
//! Extraction is purely lexical and deterministic. It understands common
//! POSIX shell and PowerShell redirection/write/delete forms, reuses the
//! policy engine's segment splitting and wrapper stripping helpers, and
//! deliberately errs on the side of recognizing a write when a command
//! clearly mutates a path while avoiding quoted text, heredoc bodies, null
//! devices and read-only commands.

use kern_core::action::normalize_rel_path;

use super::{
    executable_basename, extract_nested_commands, push_unique, rm_target_is_root_like,
    sanitize_shell_tokens, shell_wrapped_inner, split_shell_pipeline_groups, strip_one_wrapper,
    strip_shell_comments, MAX_COMMAND_DEPTH,
};

/// Extract normalized project-relative paths that `raw` writes or deletes.
///
/// Returned paths have `./` stripped, backslashes replaced with `/` and
/// absolute roots removed so `**/.env`-style protected-path globs match
/// project-relative and absolute targets alike. Paths are returned in first
/// seen order without duplicates.
pub fn extract_shell_write_paths(raw: &str) -> Vec<String> {
    extract_paths(raw, false)
}

/// Like [`extract_shell_write_paths`], but also includes shell-unescaped
/// interpretations of tokens containing backslashes so escaped spellings
/// cannot bypass protected-path matching.
pub(crate) fn extract_shell_write_path_candidates(raw: &str) -> Vec<String> {
    extract_paths(raw, true)
}

fn extract_paths(raw: &str, include_escaped_variants: bool) -> Vec<String> {
    let mut raw_paths: Vec<String> = Vec::new();
    collect_write_paths(raw, 0, &mut raw_paths);
    let mut normalized: Vec<String> = Vec::new();
    for path in raw_paths {
        let mut candidates = vec![path.clone()];
        if include_escaped_variants && path.contains('\\') {
            candidates.push(path.replace('\\', ""));
        }
        for candidate in candidates {
            if let Some(path) = normalize_extracted_path(&candidate) {
                push_unique(&mut normalized, &path);
            }
        }
    }
    normalized
}

fn collect_write_paths(raw: &str, depth: usize, out: &mut Vec<String>) {
    if depth > MAX_COMMAND_DEPTH {
        return;
    }
    let without_comments = strip_shell_comments(raw);
    let cleaned = strip_heredoc_bodies(&without_comments);
    if cleaned.trim().is_empty() {
        return;
    }

    for inner in extract_nested_commands(&cleaned) {
        collect_write_paths(&inner, depth + 1, out);
    }

    for group in split_shell_pipeline_groups(&cleaned) {
        let mut piped_inputs: Vec<String> = Vec::new();
        for segment in &group {
            extract_redirection_targets(segment, out);
            let mut current = sanitize_shell_tokens(path_tokens(segment));
            if let Some(first) = current.first() {
                let command = executable_basename(first);
                if is_ps_enumerator(&command) {
                    piped_inputs.extend(extract_ps_enumerator_paths(&current[1..]));
                }
            }
            while !current.is_empty() {
                extract_paths_from_tokens(&current, &piped_inputs, out);
                if let Some(inner) = shell_wrapped_inner(&current) {
                    collect_write_paths(&inner, depth + 1, out);
                }
                match strip_one_wrapper(&current) {
                    Some(next) if next != current => {
                        current = sanitize_shell_tokens(next);
                    }
                    _ => break,
                }
            }
        }
    }
}

fn normalize_extracted_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches(')');
    if trimmed.is_empty() || trimmed == "-" || is_null_device(trimmed) {
        return None;
    }
    if trimmed.starts_with('&')
        && trimmed.len() > 1
        && trimmed[1..]
            .chars()
            .all(|ch| ch.is_ascii_digit() || ch == '-')
    {
        return None;
    }
    let normalized = normalize_rel_path(trimmed);
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

fn is_null_device(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.eq_ignore_ascii_case("/dev/null")
        || trimmed.eq_ignore_ascii_case("$null")
        || trimmed.trim_end_matches(':').eq_ignore_ascii_case("nul")
}

/// Shell-like tokenization for path extraction. Unlike the command-variant
/// tokenizer, a backslash is preserved in ordinary words because Windows
/// paths passed through PowerShell use it as a separator; it is only treated
/// as an escape before whitespace, quotes or another backslash.
fn path_tokens(segment: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut has_token = false;
    let mut chars = segment.chars().peekable();

    while let Some(ch) = chars.next() {
        if let Some(active) = quote {
            if active == '\'' {
                if ch == '\'' {
                    quote = None;
                } else {
                    current.push(ch);
                }
                has_token = true;
                continue;
            }
            // Double quotes: preserve backslashes for Windows paths, except
            // when escaping a quote or another backslash.
            if ch == '"' {
                quote = None;
            } else if ch == '\\' {
                match chars.peek().copied() {
                    Some('"') => {
                        chars.next();
                        current.push('"');
                    }
                    Some('\\') => {
                        chars.next();
                        current.push('\\');
                    }
                    _ => current.push('\\'),
                }
            } else {
                current.push(ch);
            }
            has_token = true;
            continue;
        }

        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            has_token = true;
            continue;
        }
        if ch.is_whitespace() {
            if has_token {
                tokens.push(std::mem::take(&mut current));
                has_token = false;
            }
            continue;
        }
        if ch == '\\' {
            current.push('\\');
            has_token = true;
            continue;
        }
        current.push(ch);
        has_token = true;
    }
    if has_token {
        tokens.push(current);
    }
    tokens
}

/// Remove heredoc bodies (but keep the command line that starts them) so text
/// inside a heredoc is not mistaken for shell commands or redirections.
fn strip_heredoc_bodies(raw: &str) -> String {
    if !raw.contains('\n') {
        return raw.to_string();
    }
    let mut out = String::new();
    let mut pending: Vec<(String, bool)> = Vec::new();

    for line in raw.split_inclusive('\n') {
        let without_nl = line.strip_suffix('\n').unwrap_or(line);
        let clean = without_nl.strip_suffix('\r').unwrap_or(without_nl);
        if let Some((delimiter, strip_tabs)) = pending.first().cloned() {
            let candidate = if strip_tabs {
                clean.trim_start_matches('\t')
            } else {
                clean
            };
            if candidate == delimiter {
                pending.remove(0);
            }
            continue;
        }

        out.push_str(line);
        let chars: Vec<char> = clean.chars().collect();
        let mut index = 0usize;
        let mut quote: Option<char> = None;
        while index < chars.len() {
            let ch = chars[index];
            if let Some(active) = quote {
                if ch == active {
                    quote = None;
                }
                index += 1;
                continue;
            }
            if ch == '\'' || ch == '"' {
                quote = Some(ch);
                index += 1;
                continue;
            }
            if ch == '\\' {
                index += 2;
                continue;
            }
            if ch == '<' && index + 1 < chars.len() && chars[index + 1] == '<' {
                if index + 2 < chars.len() && chars[index + 2] == '<' {
                    index += 3;
                    continue;
                }
                index += 2;
                let mut strip_tabs = false;
                if index < chars.len() && chars[index] == '-' {
                    strip_tabs = true;
                    index += 1;
                }
                while index < chars.len() && chars[index].is_whitespace() {
                    index += 1;
                }
                let mut delimiter = String::new();
                let mut started = false;
                let mut delimiter_quote: Option<char> = None;
                while index < chars.len() {
                    let c = chars[index];
                    if let Some(q) = delimiter_quote {
                        if c == q {
                            delimiter_quote = None;
                            index += 1;
                            continue;
                        }
                        if q == '"' && c == '\\' && index + 1 < chars.len() {
                            delimiter.push(chars[index + 1]);
                            index += 2;
                            continue;
                        }
                        delimiter.push(c);
                        index += 1;
                        continue;
                    }
                    if c == '\'' || c == '"' {
                        delimiter_quote = Some(c);
                        started = true;
                        index += 1;
                        continue;
                    }
                    if c == '\\' && index + 1 < chars.len() {
                        delimiter.push(chars[index + 1]);
                        started = true;
                        index += 2;
                        continue;
                    }
                    if c.is_whitespace() || matches!(c, ';' | '&' | '|' | '<' | '>') {
                        break;
                    }
                    delimiter.push(c);
                    started = true;
                    index += 1;
                }
                if started
                    && !delimiter.is_empty()
                    && !delimiter.chars().next().is_some_and(|c| c.is_ascii_digit())
                {
                    pending.push((delimiter, strip_tabs));
                }
                continue;
            }
            index += 1;
        }
    }
    out
}

fn read_redirection_target(chars: &[char], start: usize) -> (Option<String>, usize) {
    let mut index = start;
    let mut word = String::new();
    let mut has_word = false;
    let mut quote: Option<char> = None;

    while index < chars.len() {
        let ch = chars[index];
        if let Some(active) = quote {
            if active == '\'' {
                if ch == '\'' {
                    quote = None;
                } else {
                    word.push(ch);
                }
            } else if ch == '"' {
                quote = None;
            } else if ch == '\\' {
                match chars.get(index + 1).copied() {
                    Some('"') => {
                        word.push('"');
                        index += 1;
                    }
                    Some('\\') => {
                        word.push('\\');
                        index += 1;
                    }
                    _ => word.push('\\'),
                }
            } else {
                word.push(ch);
            }
            index += 1;
            continue;
        }

        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            has_word = true;
            index += 1;
            continue;
        }
        if ch == '\\' {
            word.push('\\');
            has_word = true;
            index += 1;
            continue;
        }
        if ch.is_whitespace() || ch == '>' || ch == '<' {
            break;
        }
        word.push(ch);
        has_word = true;
        index += 1;
    }
    (has_word.then_some(word), index)
}

fn extract_redirection_targets(segment: &str, out: &mut Vec<String>) {
    let chars: Vec<char> = segment.chars().collect();
    let mut index = 0usize;
    let mut quote: Option<char> = None;
    while index < chars.len() {
        let ch = chars[index];
        if let Some(active) = quote {
            if active == '\'' {
                if ch == '\'' {
                    quote = None;
                }
                index += 1;
                continue;
            }
            if ch == '\\' && index + 1 < chars.len() {
                index += 2;
                continue;
            }
            if ch == '"' {
                quote = None;
            }
            index += 1;
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            index += 1;
            continue;
        }
        if ch == '\\' {
            index += 2;
            continue;
        }
        if ch == '>' {
            index += 1;
            if index < chars.len() && (chars[index] == '>' || chars[index] == '|') {
                index += 1;
            }
            while index < chars.len() && chars[index].is_whitespace() {
                index += 1;
            }
            if index < chars.len() && chars[index] == '&' {
                let dup = chars
                    .get(index + 1)
                    .is_some_and(|next| next.is_ascii_digit() || *next == '-');
                if dup {
                    index += 2;
                    while index < chars.len() && chars[index].is_ascii_digit() {
                        index += 1;
                    }
                    continue;
                }
                index += 1;
                while index < chars.len() && chars[index].is_whitespace() {
                    index += 1;
                }
            }
            let (target, next) = read_redirection_target(&chars, index);
            index = next;
            if let Some(target) = target {
                if !is_null_device(&target) {
                    out.push(target);
                }
            }
            continue;
        }
        index += 1;
    }
}

fn extract_paths_from_tokens(tokens: &[String], piped_inputs: &[String], out: &mut Vec<String>) {
    let Some(first) = tokens.first() else {
        return;
    };
    let command = executable_basename(first);
    let args = &tokens[1..];
    match command.as_str() {
        "rm" | "rmdir" | "unlink" => {
            let parsed = parse_unix_args(args, &[], &[]);
            out.extend(parsed.positionals);
        }
        "shred" => {
            let parsed = parse_unix_args(
                args,
                &["--iterations", "--size", "--random-source"],
                &['n', 's'],
            );
            out.extend(parsed.positionals);
        }
        "touch" => {
            let parsed = parse_unix_args(args, &["--date", "--reference"], &['d', 'r', 't']);
            out.extend(parsed.positionals);
        }
        "truncate" => {
            let parsed = parse_unix_args(args, &["--size", "--reference"], &['s', 'r']);
            out.extend(parsed.positionals);
        }
        "tee" => {
            let parsed = parse_unix_args(args, &[], &[]);
            out.extend(parsed.positionals);
        }
        "mv" => {
            let parsed = parse_unix_args(args, &["--suffix", "--target-directory"], &['S', 't']);
            if let Some(dir) = parsed.option_value(&["--target-directory", "-t"]) {
                out.push(dir.to_string());
            }
            out.extend(parsed.positionals);
        }
        "cp" | "ln" => {
            let parsed = parse_unix_args(args, &["--suffix", "--target-directory"], &['S', 't']);
            if let Some(dir) = parsed.option_value(&["--target-directory", "-t"]) {
                out.push(dir.to_string());
            } else if parsed.positionals.len() >= 2 {
                if let Some(dest) = parsed.positionals.last() {
                    out.push(dest.clone());
                }
            }
        }
        "sed" => extract_sed_paths(args, out),
        "perl" => extract_perl_paths(args, out),
        "curl" => extract_curl_paths(args, out),
        "wget" => extract_wget_paths(args, out),
        "dd" => extract_dd_paths(args, out),
        "find" => extract_find_paths(args, out),
        "git" => extract_git_paths(args, out),
        _ => {
            if let Some(kind) = ps_command_kind(&command) {
                extract_ps_command_paths(kind, args, piped_inputs, out);
            }
        }
    }
}

fn extract_sed_paths(args: &[String], out: &mut Vec<String>) {
    let mut in_place = false;
    let mut has_script_option = false;
    let mut positionals: Vec<String> = Vec::new();
    let mut end_of_options = false;
    let mut index = 0usize;

    while index < args.len() {
        let token = &args[index];
        if end_of_options {
            positionals.push(token.clone());
            index += 1;
            continue;
        }
        if token == "--" {
            end_of_options = true;
            index += 1;
            continue;
        }
        if let Some(rest) = token.strip_prefix("--") {
            let (name, has_inline) = match rest.split_once('=') {
                Some((name, _)) => (format!("--{name}"), true),
                None => (format!("--{rest}"), false),
            };
            match name.as_str() {
                "--in-place" => in_place = true,
                "--expression" | "--file" => {
                    has_script_option = true;
                    if !has_inline {
                        index += 1;
                    }
                }
                "--line-length" if !has_inline => {
                    index += 1;
                }
                _ => {}
            }
            index += 1;
            continue;
        }
        if token.starts_with('-') && token.len() > 1 {
            let chars: Vec<char> = token[1..].chars().collect();
            let mut j = 0usize;
            while j < chars.len() {
                let ch = chars[j];
                if ch == 'i' {
                    in_place = true;
                    // Any remaining characters are an attached backup suffix.
                    break;
                }
                if ch == 'e' || ch == 'f' {
                    has_script_option = true;
                    if j + 1 >= chars.len() {
                        index += 1;
                    }
                    break;
                }
                if ch == 'l' {
                    if j + 1 >= chars.len() {
                        index += 1;
                    }
                    break;
                }
                j += 1;
            }
            index += 1;
            continue;
        }
        positionals.push(token.clone());
        index += 1;
    }

    if in_place {
        let skip = usize::from(!has_script_option);
        for path in positionals.into_iter().skip(skip) {
            out.push(path);
        }
    }
}

fn extract_perl_paths(args: &[String], out: &mut Vec<String>) {
    let mut in_place = false;
    let mut has_script_option = false;
    let mut positionals: Vec<String> = Vec::new();
    let mut end_of_options = false;
    let mut index = 0usize;

    while index < args.len() {
        let token = &args[index];
        if end_of_options {
            positionals.push(token.clone());
            index += 1;
            continue;
        }
        if token == "--" {
            end_of_options = true;
            index += 1;
            continue;
        }
        if let Some(rest) = token.strip_prefix("--") {
            let name = rest.split('=').next().unwrap_or(rest);
            match name {
                "in-place" => in_place = true,
                "eval" => {
                    has_script_option = true;
                    if !rest.contains('=') {
                        index += 1;
                    }
                }
                _ => {}
            }
            index += 1;
            continue;
        }
        if token.starts_with('-') && token.len() > 1 {
            let chars: Vec<char> = token[1..].chars().collect();
            let mut j = 0usize;
            while j < chars.len() {
                match chars[j] {
                    'i' => {
                        in_place = true;
                        break;
                    }
                    'e' | 'E' => {
                        has_script_option = true;
                        if j + 1 >= chars.len() {
                            index += 1;
                        }
                        break;
                    }
                    'M' | 'm' | 'I' | 'x' => {
                        if j + 1 >= chars.len() {
                            index += 1;
                        }
                        break;
                    }
                    _ => j += 1,
                }
            }
            index += 1;
            continue;
        }
        positionals.push(token.clone());
        index += 1;
    }

    if in_place {
        let skip = usize::from(!has_script_option);
        for path in positionals.into_iter().skip(skip) {
            out.push(path);
        }
    }
}

fn extract_curl_paths(args: &[String], out: &mut Vec<String>) {
    let mut index = 0usize;
    while index < args.len() {
        let token = &args[index];
        if token == "-o" || token == "--output" {
            if let Some(value) = args.get(index + 1) {
                out.push(value.clone());
                index += 2;
                continue;
            }
        } else if let Some(value) = token.strip_prefix("--output=") {
            if !value.is_empty() {
                out.push(value.to_string());
            }
        } else if token.starts_with('-') && !token.starts_with("--") && token.len() > 1 {
            let chars: Vec<char> = token[1..].chars().collect();
            let mut j = 0usize;
            while j < chars.len() {
                let ch = chars[j];
                if ch == 'o' {
                    if j + 1 < chars.len() {
                        let value: String = chars[j + 1..].iter().collect();
                        if !value.is_empty() {
                            out.push(value);
                        }
                    } else if let Some(value) = args.get(index + 1) {
                        out.push(value.clone());
                        index += 1;
                    }
                    break;
                }
                if matches!(
                    ch,
                    'd' | 'F'
                        | 'H'
                        | 'X'
                        | 'T'
                        | 'u'
                        | 'A'
                        | 'e'
                        | 'b'
                        | 'c'
                        | 'C'
                        | 'D'
                        | 'E'
                        | 'K'
                        | 'm'
                        | 'r'
                        | 'w'
                        | 'x'
                        | 'y'
                        | 'Y'
                        | 'z'
                        | 'Q'
                ) {
                    if j + 1 >= chars.len() {
                        index += 1;
                    }
                    break;
                }
                j += 1;
            }
        }
        index += 1;
    }
}

fn extract_wget_paths(args: &[String], out: &mut Vec<String>) {
    let mut index = 0usize;
    while index < args.len() {
        let token = &args[index];
        if token == "-O" || token == "--output-document" {
            if let Some(value) = args.get(index + 1) {
                out.push(value.clone());
                index += 2;
                continue;
            }
        } else if let Some(value) = token.strip_prefix("--output-document=") {
            if !value.is_empty() {
                out.push(value.to_string());
            }
        } else if token.starts_with('-') && !token.starts_with("--") && token.len() > 1 {
            let chars: Vec<char> = token[1..].chars().collect();
            let mut j = 0usize;
            while j < chars.len() {
                let ch = chars[j];
                if ch == 'O' {
                    if j + 1 < chars.len() {
                        let value: String = chars[j + 1..].iter().collect();
                        if !value.is_empty() {
                            out.push(value);
                        }
                    } else if let Some(value) = args.get(index + 1) {
                        out.push(value.clone());
                        index += 1;
                    }
                    break;
                }
                if matches!(
                    ch,
                    'o' | 'a'
                        | 'P'
                        | 'e'
                        | 'i'
                        | 'B'
                        | 't'
                        | 'T'
                        | 'w'
                        | 'Q'
                        | 'l'
                        | 'A'
                        | 'R'
                        | 'D'
                        | 'I'
                        | 'X'
                        | 'U'
                        | 'Y'
                ) {
                    if j + 1 >= chars.len() {
                        index += 1;
                    }
                    break;
                }
                j += 1;
            }
        }
        index += 1;
    }
}

fn extract_dd_paths(args: &[String], out: &mut Vec<String>) {
    for token in args {
        if let Some(value) = token.strip_prefix("of=") {
            if !value.is_empty() {
                out.push(value.to_string());
            }
        }
    }
}

fn extract_git_paths(args: &[String], out: &mut Vec<String>) {
    let mut index = 0usize;
    while index < args.len() {
        let token = &args[index];
        if !token.starts_with('-') {
            break;
        }
        let takes_value = matches!(
            token.as_str(),
            "-C" | "-c"
                | "--git-dir"
                | "--work-tree"
                | "--namespace"
                | "--config-env"
                | "--super-prefix"
                | "--exec-path"
        );
        index += 1;
        if takes_value && index < args.len() {
            index += 1;
        }
    }
    let Some(subcommand) = args.get(index) else {
        return;
    };
    let rest = &args[index + 1..];
    match subcommand.as_str() {
        "checkout" => {
            out.extend(collect_git_positionals(
                rest,
                &["-b", "-B", "--orphan", "--conflict", "--pathspec-from-file"],
            ));
        }
        "restore" => {
            out.extend(collect_git_positionals(
                rest,
                &["--source", "-s", "--conflict", "--pathspec-from-file"],
            ));
        }
        "rm" => {
            if rest.iter().any(|token| token == "--cached") {
                return;
            }
            out.extend(collect_git_positionals(rest, &["--pathspec-from-file"]));
        }
        _ => {}
    }
}

fn collect_git_positionals(args: &[String], value_options: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut index = 0usize;
    while index < args.len() {
        let token = &args[index];
        if token == "--" {
            out.extend(args[index + 1..].iter().cloned());
            break;
        }
        if token.starts_with('-') && token != "-" {
            if value_options.contains(&token.as_str()) {
                index += 2;
                continue;
            }
            index += 1;
            continue;
        }
        out.push(token.clone());
        index += 1;
    }
    out
}

fn extract_find_paths(args: &[String], out: &mut Vec<String>) {
    let mut index = 0usize;
    while index < args.len() {
        let token = &args[index];
        if matches!(token.as_str(), "-H" | "-L" | "-P") || token.starts_with("-O") {
            index += 1;
            continue;
        }
        if token == "-D" {
            index += 2;
            continue;
        }
        break;
    }

    let mut roots: Vec<String> = Vec::new();
    while index < args.len() {
        let token = &args[index];
        if token.starts_with('-') || matches!(token.as_str(), "!" | "(" | ")" | ",") {
            break;
        }
        roots.push(token.clone());
        index += 1;
    }
    if roots.is_empty() {
        roots.push(".".to_string());
    }

    let mut name_patterns: Vec<String> = Vec::new();
    let mut path_patterns: Vec<String> = Vec::new();
    let mut has_delete = false;
    let mut exec_chunks: Vec<Vec<String>> = Vec::new();
    while index < args.len() {
        let token = args[index].as_str();
        match token {
            "-name" | "-iname" => {
                if let Some(value) = args.get(index + 1) {
                    name_patterns.push(value.clone());
                    index += 2;
                    continue;
                }
            }
            "-path" | "-ipath" | "-wholename" | "-iwholename" | "-regex" | "-iregex" => {
                if let Some(value) = args.get(index + 1) {
                    path_patterns.push(value.clone());
                    index += 2;
                    continue;
                }
            }
            "-delete" => {
                has_delete = true;
            }
            "-exec" | "-execdir" | "-ok" | "-okdir" => {
                index += 1;
                let mut chunk: Vec<String> = Vec::new();
                while index < args.len() {
                    let current = &args[index];
                    if matches!(current.as_str(), ";" | "\\;" | "+") {
                        index += 1;
                        break;
                    }
                    chunk.push(current.clone());
                    index += 1;
                }
                if !chunk.is_empty() {
                    exec_chunks.push(chunk);
                }
                continue;
            }
            _ => {}
        }
        index += 1;
    }

    let mut candidates: Vec<String> = Vec::new();
    if !name_patterns.is_empty() {
        for root in &roots {
            let trimmed = root.trim();
            let prefix = if trimmed.is_empty() || trimmed == "." || trimmed == "./" {
                String::new()
            } else {
                format!("{}/", trimmed.trim_end_matches('/'))
            };
            for pattern in &name_patterns {
                candidates.push(format!("{prefix}{pattern}"));
            }
        }
    } else if path_patterns.is_empty() {
        for root in &roots {
            let trimmed = root.trim().trim_end_matches('/');
            if trimmed.is_empty() || trimmed == "." {
                candidates.push("**".to_string());
            } else {
                candidates.push(format!("{trimmed}/**"));
            }
        }
    }
    candidates.extend(path_patterns.iter().cloned());

    if has_delete {
        out.extend(candidates.iter().cloned());
    }

    for chunk in exec_chunks {
        for variant in expand_find_placeholders(&chunk, &candidates, &roots) {
            let tokens = sanitize_shell_tokens(variant);
            if !tokens.is_empty() {
                extract_paths_from_tokens(&tokens, &[], out);
            }
        }
    }
}

fn expand_find_placeholders(
    chunk: &[String],
    candidates: &[String],
    roots: &[String],
) -> Vec<Vec<String>> {
    if !chunk.iter().any(|token| token.contains("{}")) {
        return vec![chunk.to_vec()];
    }
    let replacements: Vec<String> = if candidates.is_empty() {
        roots.to_vec()
    } else {
        candidates.to_vec()
    };
    replacements
        .into_iter()
        .map(|replacement| {
            chunk
                .iter()
                .map(|token| token.replace("{}", &replacement))
                .collect()
        })
        .collect()
}

#[derive(Default)]
struct UnixArgs {
    positionals: Vec<String>,
    option_values: Vec<(String, String)>,
}

impl UnixArgs {
    fn option_value(&self, names: &[&str]) -> Option<&str> {
        self.option_values
            .iter()
            .rev()
            .find(|(name, _)| names.iter().any(|candidate| candidate == name))
            .map(|(_, value)| value.as_str())
    }
}

fn parse_unix_args(
    args: &[String],
    long_value_options: &[&str],
    short_value_options: &[char],
) -> UnixArgs {
    let mut parsed = UnixArgs::default();
    let mut end_of_options = false;
    let mut index = 0usize;
    while index < args.len() {
        let token = &args[index];
        if end_of_options {
            parsed.positionals.push(token.clone());
            index += 1;
            continue;
        }
        if token == "--" {
            end_of_options = true;
            index += 1;
            continue;
        }
        if let Some(rest) = token.strip_prefix("--") {
            if rest.is_empty() {
                end_of_options = true;
                index += 1;
                continue;
            }
            let (name, inline) = match rest.split_once('=') {
                Some((name, value)) => (format!("--{name}"), Some(value.to_string())),
                None => (format!("--{rest}"), None),
            };
            if long_value_options.iter().any(|option| *option == name) {
                if let Some(value) = inline {
                    parsed.option_values.push((name, value));
                } else if index + 1 < args.len() {
                    parsed.option_values.push((name, args[index + 1].clone()));
                    index += 1;
                }
            } else if let Some(value) = inline {
                parsed.option_values.push((name, value));
            }
            index += 1;
            continue;
        }
        if token.starts_with('-') && token.len() > 1 {
            let chars: Vec<char> = token[1..].chars().collect();
            let mut j = 0usize;
            let mut consumed_next = false;
            while j < chars.len() {
                let ch = chars[j];
                if short_value_options.contains(&ch) {
                    let name = format!("-{ch}");
                    if j + 1 < chars.len() {
                        let value: String = chars[j + 1..].iter().collect();
                        parsed.option_values.push((name, value));
                    } else if index + 1 < args.len() {
                        parsed.option_values.push((name, args[index + 1].clone()));
                        consumed_next = true;
                    }
                    break;
                }
                j += 1;
            }
            if consumed_next {
                index += 1;
            }
            index += 1;
            continue;
        }
        parsed.positionals.push(token.clone());
        index += 1;
    }
    parsed
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PsCommandKind {
    Remove,
    SetContent,
    AddContent,
    ClearContent,
    OutFile,
    Move,
    Copy,
    Rename,
    New,
}

fn ps_command_kind(command: &str) -> Option<PsCommandKind> {
    match command {
        "remove-item" | "ri" | "del" | "erase" | "rd" => Some(PsCommandKind::Remove),
        "set-content" | "sc" => Some(PsCommandKind::SetContent),
        "add-content" | "ac" => Some(PsCommandKind::AddContent),
        "clear-content" => Some(PsCommandKind::ClearContent),
        "out-file" => Some(PsCommandKind::OutFile),
        "move-item" | "mi" | "move" => Some(PsCommandKind::Move),
        "copy-item" | "cpi" | "copy" => Some(PsCommandKind::Copy),
        "rename-item" | "rni" => Some(PsCommandKind::Rename),
        "new-item" => Some(PsCommandKind::New),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PsParamKind {
    Path,
    SourceIgnore,
    Value,
    Switch,
    Unknown,
}

const PS_VALUE_PARAMS: &[&str] = &[
    "value",
    "encoding",
    "filter",
    "include",
    "exclude",
    "credential",
    "erroraction",
    "warningaction",
    "informationaction",
    "errorvariable",
    "outvariable",
    "pipelinevariable",
    "stream",
    "width",
    "itemtype",
    "type",
    "fromsession",
    "tosession",
    "inputobject",
    "totalcount",
    "head",
    "tail",
    "first",
    "last",
    "skip",
    "delimiter",
    "property",
    "expandproperty",
    "displayproperty",
];

const PS_SWITCH_PARAMS: &[&str] = &[
    "recurse",
    "force",
    "passthru",
    "nonewline",
    "append",
    "noclobber",
    "confirm",
    "whatif",
    "verbose",
    "debug",
    "asbytestream",
    "container",
    "usebasicparsing",
    "raw",
    "wait",
];

fn ps_path_param_names(kind: PsCommandKind) -> &'static [&'static str] {
    match kind {
        PsCommandKind::Remove => &["path", "literalpath", "pspath", "lp"],
        PsCommandKind::SetContent
        | PsCommandKind::AddContent
        | PsCommandKind::ClearContent
        | PsCommandKind::OutFile => &[
            "path",
            "literalpath",
            "filepath",
            "destination",
            "pspath",
            "lp",
        ],
        PsCommandKind::Move => &["path", "literalpath", "destination", "pspath", "lp"],
        PsCommandKind::Copy => &["destination"],
        PsCommandKind::Rename => &["path", "literalpath", "newname", "pspath", "lp"],
        PsCommandKind::New => &["path", "literalpath", "name", "destination", "pspath", "lp"],
    }
}

fn ps_param_kind(kind: PsCommandKind, name: &str) -> PsParamKind {
    if ps_path_param_names(kind).contains(&name) {
        return PsParamKind::Path;
    }
    if kind == PsCommandKind::Copy && ["path", "literalpath", "pspath", "lp"].contains(&name) {
        return PsParamKind::SourceIgnore;
    }
    if PS_VALUE_PARAMS.contains(&name) {
        return PsParamKind::Value;
    }
    if PS_SWITCH_PARAMS.contains(&name) {
        return PsParamKind::Switch;
    }
    PsParamKind::Unknown
}

#[derive(Default)]
struct PsParsed {
    extracted_params: Vec<String>,
    positionals: Vec<String>,
    source_ignored: bool,
    recursive: bool,
    force: bool,
}

fn parse_ps_tokens(kind: PsCommandKind, args: &[String]) -> PsParsed {
    let mut parsed = PsParsed::default();
    let mut end_of_params = false;
    let mut index = 0usize;

    while index < args.len() {
        let token = &args[index];
        if !end_of_params && token == "--" {
            end_of_params = true;
            index += 1;
            continue;
        }
        if !end_of_params && token.starts_with('-') && token.len() > 1 && token != "-" {
            let trimmed = token.trim_start_matches('-');
            if trimmed.is_empty() {
                end_of_params = true;
                index += 1;
                continue;
            }
            let split_at = trimmed.find([':', '=']);
            let (name_raw, inline) = match split_at {
                Some(at) => (
                    &trimmed[..at],
                    Some(trimmed[at + 1..].trim_matches(['"', '\'']).to_string()),
                ),
                None => (trimmed, None),
            };
            let name = name_raw.to_ascii_lowercase();
            if kind == PsCommandKind::Remove && !name.is_empty() {
                if "recurse".starts_with(&name) {
                    parsed.recursive = true;
                }
                if "force".starts_with(&name) {
                    parsed.force = true;
                }
            }
            let param_kind = ps_param_kind(kind, &name);
            match param_kind {
                PsParamKind::Path => {
                    let value = match inline {
                        Some(value) => Some(value),
                        None if index + 1 < args.len() => {
                            index += 1;
                            Some(args[index].clone())
                        }
                        None => None,
                    };
                    if let Some(value) = value {
                        parsed.extracted_params.push(value);
                    }
                }
                PsParamKind::SourceIgnore => {
                    if !name.is_empty() {
                        parsed.source_ignored = true;
                    }
                    if inline.is_none() && index + 1 < args.len() {
                        index += 1;
                    }
                }
                PsParamKind::Value => {
                    if inline.is_none() && index + 1 < args.len() {
                        index += 1;
                    }
                }
                PsParamKind::Switch | PsParamKind::Unknown => {}
            }
            index += 1;
            continue;
        }
        parsed.positionals.push(token.clone());
        index += 1;
    }
    parsed
}

fn push_ps_path_value(value: &str, out: &mut Vec<String>) {
    for part in value.split(',') {
        let trimmed = part.trim();
        if !trimmed.is_empty() {
            out.push(trimmed.to_string());
        }
    }
}

fn extract_ps_command_paths(
    kind: PsCommandKind,
    args: &[String],
    piped_inputs: &[String],
    out: &mut Vec<String>,
) {
    let parsed = parse_ps_tokens(kind, args);
    match kind {
        PsCommandKind::Remove
        | PsCommandKind::ClearContent
        | PsCommandKind::Move
        | PsCommandKind::Rename => {
            let had_explicit =
                !parsed.extracted_params.is_empty() || !parsed.positionals.is_empty();
            for value in &parsed.extracted_params {
                push_ps_path_value(value, out);
            }
            for value in &parsed.positionals {
                push_ps_path_value(value, out);
            }
            if !had_explicit && kind == PsCommandKind::Remove {
                for value in piped_inputs {
                    push_ps_path_value(value, out);
                }
            }
        }
        PsCommandKind::SetContent
        | PsCommandKind::AddContent
        | PsCommandKind::OutFile
        | PsCommandKind::New => {
            for value in &parsed.extracted_params {
                push_ps_path_value(value, out);
            }
            if parsed.extracted_params.is_empty() {
                if let Some(first) = parsed.positionals.first() {
                    push_ps_path_value(first, out);
                }
            }
        }
        PsCommandKind::Copy => {
            if !parsed.extracted_params.is_empty() {
                for value in &parsed.extracted_params {
                    push_ps_path_value(value, out);
                }
            } else {
                let needed = if parsed.source_ignored { 1 } else { 2 };
                if parsed.positionals.len() >= needed {
                    if let Some(last) = parsed.positionals.last() {
                        push_ps_path_value(last, out);
                    }
                }
            }
        }
    }
}

/// Map PowerShell root deletes (`Remove-Item -Recurse -Force C:\`, `/`, `~`)
/// onto the canonical `rm -rf /` / `rm -rf ~` command shapes used by the
/// restricted-command list.
pub(crate) fn canonical_powershell_rm_variant(tokens: &[String]) -> Option<String> {
    let first = tokens.first()?;
    if !matches!(
        executable_basename(first).as_str(),
        "remove-item" | "ri" | "del" | "erase" | "rd"
    ) {
        return None;
    }
    let parsed = parse_ps_tokens(PsCommandKind::Remove, &tokens[1..]);
    if !(parsed.recursive && parsed.force) {
        return None;
    }
    let mut targets: Vec<String> = Vec::new();
    for value in &parsed.extracted_params {
        push_ps_path_value(value, &mut targets);
    }
    for value in &parsed.positionals {
        push_ps_path_value(value, &mut targets);
    }
    let root = targets.iter().any(|target| rm_target_is_root_like(target));
    let home = targets.iter().any(|target| ps_target_is_home_like(target));
    if root {
        Some("rm -rf /".to_string())
    } else if home {
        Some("rm -rf ~".to_string())
    } else {
        None
    }
}

fn ps_target_is_home_like(target: &str) -> bool {
    let trimmed = target.trim().trim_end_matches(['/', '\\']);
    let lower = trimmed.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "~" | "~/*"
            | "$home"
            | "${home}"
            | "$home/*"
            | "${home}/*"
            | "$env:userprofile"
            | "${env:userprofile}"
            | "$env:userprofile/*"
            | "$env:userprofile\\*"
            | "${env:userprofile}/*"
            | "${env:userprofile}\\*"
            | "$env:home"
            | "${env:home}"
            | "$env:home/*"
            | "$env:home\\*"
            | "${env:home}/*"
            | "${env:home}\\*"
            | "%userprofile%"
            | "%home%"
    )
}

fn is_ps_enumerator(command: &str) -> bool {
    matches!(
        command,
        "get-childitem" | "gci" | "ls" | "dir" | "get-item" | "gi"
    )
}

fn extract_ps_enumerator_paths(args: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut index = 0usize;
    while index < args.len() {
        let token = &args[index];
        if token == "--" {
            index += 1;
            continue;
        }
        if token.starts_with('-') && token.len() > 1 {
            let trimmed = token.trim_start_matches('-');
            let split_at = trimmed.find([':', '=']);
            let (name_raw, inline) = match split_at {
                Some(at) => (
                    &trimmed[..at],
                    Some(trimmed[at + 1..].trim_matches(['"', '\'']).to_string()),
                ),
                None => (trimmed, None),
            };
            let name = name_raw.to_ascii_lowercase();
            match name.as_str() {
                "filter" | "path" | "literalpath" | "include" => {
                    if let Some(value) = inline {
                        push_ps_path_value(&value, &mut out);
                    } else if let Some(value) = args.get(index + 1) {
                        push_ps_path_value(value, &mut out);
                        index += 1;
                    }
                }
                "exclude" | "depth" | "attributes"
                    if inline.is_none() && index + 1 < args.len() =>
                {
                    index += 1;
                }
                _ => {}
            }
            index += 1;
            continue;
        }
        push_ps_path_value(token, &mut out);
        index += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_redirection_targets() {
        let cases = [
            ("echo x > .env", vec![".env"]),
            ("echo x >> .env", vec![".env"]),
            ("echo x 2> .env", vec![".env"]),
            ("echo x 2>>.env", vec![".env"]),
            ("echo x &> .env", vec![".env"]),
            ("echo x >| .env", vec![".env"]),
            ("echo x >.env", vec![".env"]),
            ("echo x > .\\.env", vec![".env"]),
            ("echo x > ./config/.env", vec!["config/.env"]),
            ("echo x > /tmp/project/.env", vec!["tmp/project/.env"]),
            ("echo x > C:\\repo\\.env", vec!["C:/repo/.env"]),
            ("echo x > \"C:\\repo\\.env\"", vec!["C:/repo/.env"]),
            ("echo x > out.txt", vec!["out.txt"]),
        ];
        for (command, expected) in cases {
            assert_eq!(
                extract_shell_write_paths(command),
                expected,
                "command `{command}`"
            );
        }

        for command in [
            "cargo test 2>&1",
            "ls > /dev/null",
            "echo x > $null",
            "echo x > NUL",
            "echo \".env > x\"",
            "echo \"a > b\"",
            "echo x > /dev/null 2>&1",
        ] {
            assert!(
                extract_shell_write_paths(command).is_empty(),
                "expected no paths for `{command}`, got {:?}",
                extract_shell_write_paths(command)
            );
        }
    }

    #[test]
    fn extracts_posix_write_and_delete_paths() {
        let cases = [
            ("rm .env", vec![".env"]),
            ("rm -rf -- .env", vec![".env"]),
            ("rmdir .env", vec![".env"]),
            ("unlink .env", vec![".env"]),
            ("shred -u .env", vec![".env"]),
            ("truncate -s 0 .env", vec![".env"]),
            ("touch .env", vec![".env"]),
            ("touch -d 2026-01-01 .env", vec![".env"]),
            ("tee .env", vec![".env"]),
            ("tee -a .env", vec![".env"]),
            ("mv .env other.txt", vec![".env", "other.txt"]),
            ("mv -t dir .env", vec!["dir", ".env"]),
            ("cp src.txt .env", vec![".env"]),
            ("cp .env.example out.txt", vec!["out.txt"]),
            ("cp -t dir .env.example", vec!["dir"]),
            ("sed -i 's/a/b/' .env", vec![".env"]),
            ("sed -i.bak 's/a/b/' .env", vec![".env"]),
            ("sed -i -e 's/a/b/' .env", vec![".env"]),
            ("sed --in-place 's/a/b/' .env", vec![".env"]),
            ("sudo rm .env", vec![".env"]),
            ("env FOO=1 rm .env", vec![".env"]),
            ("bash -c 'echo x > .env'", vec![".env"]),
            ("echo $(rm .env)", vec![".env"]),
            ("echo x | tee .env", vec![".env"]),
            ("rm -rf target", vec!["target"]),
            ("echo x > src/env.rs", vec!["src/env.rs"]),
        ];
        for (command, expected) in cases {
            assert_eq!(
                extract_shell_write_paths(command),
                expected,
                "command `{command}`"
            );
        }

        for command in [
            "cat .env",
            "grep -r \".env\" src",
            "sed 's/a/b/' .env",
            "git commit -m \"remove .env; rm .env\"",
            "ls > /dev/null",
            "git status",
        ] {
            let paths = extract_shell_write_paths(command);
            assert!(
                paths.is_empty(),
                "expected no paths for `{command}`, got {paths:?}"
            );
        }
    }

    #[test]
    fn extracts_additional_posix_commands() {
        let cases = [
            ("find . -name .env -delete", vec![".env"]),
            ("find . -name \".env*\" -exec rm {} \\;", vec![".env*"]),
            ("find . -name \"*.tmp\" -delete", vec!["*.tmp"]),
            ("curl -o .env URL", vec![".env"]),
            ("curl --output .env URL", vec![".env"]),
            ("wget -O .env URL", vec![".env"]),
            ("dd if=x of=.env", vec![".env"]),
            ("perl -pi -e s/a/b/ .env", vec![".env"]),
            ("git checkout -- .env", vec![".env"]),
            ("git restore .env", vec![".env"]),
            ("git rm .env", vec![".env"]),
            ("find . -exec rm .env \\;", vec![".env"]),
        ];
        for (command, expected) in cases {
            assert_eq!(
                extract_shell_write_paths(command),
                expected,
                "command `{command}`"
            );
        }
        assert!(extract_shell_write_paths("git rm --cached .env").is_empty());
        assert!(extract_shell_write_paths("curl https://x/.env.example").is_empty());
        assert!(extract_shell_write_paths("ls # > .env").is_empty());
        assert!(extract_shell_write_paths("echo foo#bar > out.txt") == vec!["out.txt"]);
    }

    #[test]
    fn extracts_powershell_write_and_delete_paths() {
        let cases = [
            ("Remove-Item .env", vec![".env"]),
            ("Remove-Item -Path .env", vec![".env"]),
            ("Remove-Item -LiteralPath .\\.env", vec![".env"]),
            ("remove-item -path \"C:\\repo\\.env\"", vec!["C:/repo/.env"]),
            ("ri -Recurse -Force .env", vec![".env"]),
            ("del .env", vec![".env"]),
            ("erase .env", vec![".env"]),
            ("rd .env", vec![".env"]),
            ("Set-Content -Path .env -Value x", vec![".env"]),
            ("Set-Content .env x", vec![".env"]),
            ("Set-Content out.txt \".env\"", vec!["out.txt"]),
            ("Set-Content -Path out.txt .env", vec!["out.txt"]),
            ("Add-Content -Path out.txt -Value .env", vec!["out.txt"]),
            (
                "Out-File -FilePath out.txt -InputObject .env",
                vec!["out.txt"],
            ),
            ("New-Item -Path out.txt -Value .env", vec!["out.txt"]),
            ("Remove-Item -Path target -Exclude .env", vec!["target"]),
            ("Remove-Item -Recurse target", vec!["target"]),
            ("Remove-Item -Path target", vec!["target"]),
            (
                "Copy-Item -Path .env.example -Destination out.txt",
                vec!["out.txt"],
            ),
            ("sc .env x", vec![".env"]),
            ("Add-Content -Path .env -Value x", vec![".env"]),
            ("ac .env x", vec![".env"]),
            ("Clear-Content -Path .env", vec![".env"]),
            ("Out-File -FilePath .env", vec![".env"]),
            ("Out-File .env", vec![".env"]),
            ("Move-Item .env other.txt", vec![".env", "other.txt"]),
            (
                "Move-Item -Path .env -Destination other.txt",
                vec![".env", "other.txt"],
            ),
            ("mi .env other.txt", vec![".env", "other.txt"]),
            ("move .env other.txt", vec![".env", "other.txt"]),
            ("Copy-Item src.txt .env", vec![".env"]),
            ("Copy-Item -Path src.txt -Destination .env", vec![".env"]),
            ("Copy-Item -Path src.txt .env", vec![".env"]),
            ("Copy-Item .env.example out.txt", vec!["out.txt"]),
            ("cpi src.txt .env", vec![".env"]),
            ("copy src.txt .env", vec![".env"]),
            ("Rename-Item .env other.txt", vec![".env", "other.txt"]),
            (
                "Rename-Item -Path config.txt -NewName .env",
                vec!["config.txt", ".env"],
            ),
            ("New-Item .env", vec![".env"]),
            ("New-Item -Path .env -ItemType File", vec![".env"]),
            ("New-Item -Path dir -Name .env", vec!["dir", ".env"]),
            ("pwsh -Command \"Remove-Item -Path .env\"", vec![".env"]),
            (
                "powershell -NoProfile -Command \"Set-Content -Path .env -Value x\"",
                vec![".env"],
            ),
        ];
        for (command, expected) in cases {
            assert_eq!(
                extract_shell_write_paths(command),
                expected,
                "command `{command}`"
            );
        }

        for command in ["Get-Content .env", "cat .env", "Get-Item .env"] {
            let paths = extract_shell_write_paths(command);
            assert!(
                paths.is_empty(),
                "expected no paths for `{command}`, got {paths:?}"
            );
        }
    }

    #[test]
    fn heredocs_and_quoted_text_do_not_create_write_paths() {
        let heredoc = "cat <<'EOF' > README.md\nRemove-Item .env\necho x > .env\n.env\nEOF\n";
        assert_eq!(extract_shell_write_paths(heredoc), vec!["README.md"]);

        let allowed_heredoc = "cat <<EOF > README.md\nmention .env here\nEOF\n";
        assert_eq!(
            extract_shell_write_paths(allowed_heredoc),
            vec!["README.md"]
        );

        assert!(extract_shell_write_paths("cat <<EOF\n.env\nEOF\n").is_empty());
        assert!(extract_shell_write_paths("echo \"a > .env\"").is_empty());
        assert!(extract_shell_write_paths("echo \".env > x\"").is_empty());
    }

    #[test]
    fn maps_powershell_root_delete_to_canonical_rm() {
        let tokens = |command: &str| super::super::shell_tokens(command);
        for command in [
            "Remove-Item -Recurse -Force C:\\",
            "Remove-Item -Recurse -Force /",
            "remove-item -recurse -force C:/",
            "ri -Recurse -Force C:\\",
            "del -Recurse -Force /",
            "Remove-Item -Path C:\\ -Recurse -Force",
        ] {
            assert_eq!(
                canonical_powershell_rm_variant(&tokens(command)).as_deref(),
                Some("rm -rf /"),
                "command `{command}`"
            );
        }
        for command in [
            "Remove-Item -Recurse -Force ~",
            "Remove-Item -Recurse -Force ~/",
            "Remove-Item -Recurse -Force ~/*",
            "Remove-Item -Recurse -Force $HOME",
        ] {
            assert_eq!(
                canonical_powershell_rm_variant(&tokens(command)).as_deref(),
                Some("rm -rf ~"),
                "command `{command}`"
            );
        }
        for command in [
            "Remove-Item -Recurse target",
            "Remove-Item -Force target",
            "Remove-Item -Recurse -Force C:\\repo",
            "Remove-Item -Path .env",
            "Write-Output C:\\",
        ] {
            assert_eq!(
                canonical_powershell_rm_variant(&tokens(command)),
                None,
                "command `{command}`"
            );
        }
    }
}
