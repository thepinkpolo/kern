//! Incremental reader for Claude Code JSONL transcripts.
//!
//! The reader measures real token usage (deduplicating split/replayed API
//! responses) and collects a small amount of factual context that can be
//! handed to the next session. It never loads a whole transcript into memory:
//! [`TranscriptState::update_from_file`] consumes complete lines starting at
//! the saved byte offset and leaves a trailing partial line for the next call.
//!
//! Unknown lines, unknown fields and malformed JSON are ignored: reading a
//! transcript must never break a hook.

use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::Path;

use kern_core::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Maximum number of message-id hashes remembered for deduplication.
const MAX_TRACKED_MESSAGE_IDS: usize = 20_000;
/// Maximum number of recent user prompts kept in the state.
const MAX_RECENT_PROMPTS: usize = 4;
/// Character limit for each stored prompt. A longer one keeps its start and its
/// end, where the actual request or a condition often stands.
const PROMPT_MAX_CHARS: usize = 600;
/// Characters kept from the end of a prompt that is over the limit.
const PROMPT_TAIL_CHARS: usize = 250;
/// Maximum number of standing instructions kept in the state.
const MAX_INSTRUCTIONS: usize = 5;
/// Longer sentences and prompts are pasted material rather than instructions.
const INSTRUCTION_MAX_CHARS: usize = 200;
const INSTRUCTION_PROMPT_MAX_CHARS: usize = 4000;
/// Words that make a sentence hold beyond the request it was said in.
const INSTRUCTION_MARKERS: &[&str] = &[
    "from now on",
    "for later",
    "going forward",
    "always",
    "never",
    "remember that",
    "keep in mind",
    "bundan sonra",
    "bundan böyle",
    "her zaman",
    "daima",
    "asla",
    "hiçbir zaman",
    "unutma",
    "aklında",
];
/// Maximum number of edited file paths kept in the state.
const MAX_EDITED_FILES: usize = 20;
/// Character limit for the last assistant text kept in the state.
const ASSISTANT_TEXT_MAX_CHARS: usize = 700;

/// Number of prompts included in a handoff.
const HANDOFF_PROMPTS: usize = 3;
/// Number of edited files included in a handoff.
const HANDOFF_MAX_FILES: usize = 10;
/// Character limit for the last reply in a handoff.
const HANDOFF_REPLY_MAX_CHARS: usize = 400;

/// Prompts beginning with these markers are harness/system noise, not real
/// user prompts.
const IGNORED_PROMPT_PREFIXES: &[&str] = &[
    "<system-reminder>",
    "<command-",
    "<local-command",
    "<task-notification>",
    "Caveat:",
    "[Request interrupted",
];

/// Tool names whose `file_path`/`notebook_path` input marks a file as edited.
const EDIT_TOOL_NAMES: &[&str] = &["Edit", "Write", "MultiEdit", "NotebookEdit"];

/// Usage block of one assistant API response.
#[derive(Debug, Clone, Copy, Default)]
struct Usage {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_creation: u64,
}

impl Usage {
    fn context(self) -> u64 {
        self.input
            .saturating_add(self.cache_read)
            .saturating_add(self.cache_creation)
    }
}

/// Last known usage and model for a deduplicated message id.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct SeenRequest {
    model: String,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_creation: u64,
}

/// Incremental state for a single Claude Code transcript.
///
/// The private fields track message-id hashes so that split response chunks
/// update one request (last seen usage wins) and replays of older messages
/// never double count. Serialization includes this bookkeeping so dedupe still
/// works after the state is persisted.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TranscriptState {
    /// Byte offset of the next unread line in the transcript file.
    pub offset: u64,
    /// Number of distinct assistant API responses seen.
    pub requests: u64,
    /// Total uncached input tokens.
    pub input_tokens: u64,
    /// Total output tokens.
    pub output_tokens: u64,
    /// Total cache-read input tokens.
    pub cache_read_tokens: u64,
    /// Total cache-creation input tokens.
    pub cache_creation_tokens: u64,
    /// `input + cache_read + cache_creation` of the last main-chain request.
    pub context_tokens: u64,
    /// Peak main-chain context size observed.
    pub peak_context_tokens: u64,
    /// Number of requests per model.
    pub models: BTreeMap<String, u64>,
    /// Last few real user prompts, newest last, each at most 600 chars.
    pub recent_prompts: Vec<String>,
    /// Sentences in which the user said how to work from then on, oldest first.
    pub instructions: Vec<String>,
    /// Recently edited files, most recent last, unique, at most 20.
    pub edited_files: Vec<String>,
    /// Last non-empty assistant text, at most 700 chars.
    pub last_assistant_text: Option<String>,
    /// Dedupe table keyed by 64-bit FNV-1a hash of `message.id`.
    ///
    /// A 64-bit hash keeps memory tiny (~40 bytes per seen id) and collision
    /// probability negligible for 20k ids. The table is bounded to
    /// [`MAX_TRACKED_MESSAGE_IDS`] entries with FIFO eviction: replays from a
    /// resume affect recent messages, which stay in the window, while ids old
    /// enough to be evicted are extremely unlikely to be replayed verbatim.
    seen_requests: BTreeMap<u64, SeenRequest>,
    /// Insertion order of [`Self::seen_requests`] keys for FIFO eviction.
    seen_order: VecDeque<u64>,
    /// Hash of the most recent main-chain message id, if it had one.
    last_main_request: Option<u64>,
}

impl TranscriptState {
    /// Incrementally consume complete new lines from `path`.
    ///
    /// Starts at `self.offset`. A trailing line without a newline is left
    /// unread so it can be processed once it is complete. If the file shrank
    /// below the saved offset, the state is reset and the file is read from
    /// the beginning. Malformed or unknown lines are skipped without failing.
    pub fn update_from_file(&mut self, path: &Path) -> Result<()> {
        let file = File::open(path)?;
        let file_len = file.metadata()?.len();
        if file_len < self.offset {
            *self = Self::default();
        }

        let mut reader = BufReader::with_capacity(64 * 1024, file);
        if self.offset > 0 {
            reader.seek(SeekFrom::Start(self.offset))?;
        }

        let mut new_offset = self.offset;
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let read = reader.read_until(b'\n', &mut buf)?;
            if read == 0 {
                break;
            }
            if buf.last() != Some(&b'\n') {
                // Incomplete trailing line: leave it for the next call.
                break;
            }
            new_offset = new_offset.saturating_add(read as u64);
            let mut line = &buf[..buf.len() - 1];
            if line.last() == Some(&b'\r') {
                line = &line[..line.len() - 1];
            }
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            self.process_line(line);
        }
        self.offset = new_offset;
        Ok(())
    }

    /// Relative API price weights for the accumulated token totals.
    ///
    /// Formula: `input*1 + cache_creation*1.25 + cache_read*0.1 + output*5`.
    /// These are relative API price weights, NOT an official subscription-limit
    /// formula.
    pub fn weighted_tokens(&self) -> f64 {
        self.input_tokens as f64
            + self.cache_creation_tokens as f64 * 1.25
            + self.cache_read_tokens as f64 * 0.1
            + self.output_tokens as f64 * 5.0
    }

    fn process_line(&mut self, line: &[u8]) {
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let Some(object) = value.as_object() else {
            return;
        };
        match object.get("type").and_then(Value::as_str) {
            Some("assistant") => self.process_assistant(object),
            Some("user") => self.process_user(object),
            // `{"type":"system","subtype":"compact_boundary"}` and all other
            // unknown lines are intentionally ignored. Compaction does not
            // reset cumulative usage or handoff facts.
            _ => {}
        }
    }

    fn process_assistant(&mut self, object: &Map<String, Value>) {
        let is_sidechain = object
            .get("isSidechain")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let Some(message) = object.get("message").and_then(Value::as_object) else {
            return;
        };

        if let Some(usage) = message.get("usage").and_then(Value::as_object) {
            let usage = Usage {
                input: json_u64(usage.get("input_tokens")),
                output: json_u64(usage.get("output_tokens")),
                cache_read: json_u64(usage.get("cache_read_input_tokens")),
                cache_creation: json_u64(usage.get("cache_creation_input_tokens")),
            };
            let id = message
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty());
            let model = message
                .get("model")
                .and_then(Value::as_str)
                .filter(|model| !model.is_empty())
                .unwrap_or("unknown");
            self.record_request(id, model, is_sidechain, usage);
        }

        if is_sidechain {
            return;
        }
        let (text, files) = assistant_content(message);
        for file in files {
            self.remember_edit(file);
        }
        if !text.is_empty() {
            self.last_assistant_text = Some(truncate_chars(&text, ASSISTANT_TEXT_MAX_CHARS));
        }
    }

    fn process_user(&mut self, object: &Map<String, Value>) {
        let is_sidechain = object
            .get("isSidechain")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let is_meta = object
            .get("isMeta")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if is_sidechain || is_meta {
            return;
        }
        let Some(message) = object.get("message").and_then(Value::as_object) else {
            return;
        };
        let raw = user_text(message);
        if raw.is_empty() {
            return;
        }
        let cleaned = strip_system_reminders(&raw);
        let prompt = single_line(&cleaned);
        if prompt.is_empty()
            || IGNORED_PROMPT_PREFIXES
                .iter()
                .any(|p| prompt.starts_with(p))
        {
            return;
        }
        for sentence in standing_instructions(&cleaned) {
            self.instructions.retain(|known| known != &sentence);
            self.instructions.push(sentence);
        }
        let excess = self.instructions.len().saturating_sub(MAX_INSTRUCTIONS);
        self.instructions.drain(..excess);
        let prompt = shorten_middle(&prompt, PROMPT_MAX_CHARS, PROMPT_TAIL_CHARS);
        self.recent_prompts.push(prompt);
        while self.recent_prompts.len() > MAX_RECENT_PROMPTS {
            self.recent_prompts.remove(0);
        }
    }

    fn remember_edit(&mut self, path: String) {
        if let Some(position) = self.edited_files.iter().position(|file| file == &path) {
            self.edited_files.remove(position);
        }
        self.edited_files.push(path);
        while self.edited_files.len() > MAX_EDITED_FILES {
            self.edited_files.remove(0);
        }
    }

    fn record_request(&mut self, id: Option<&str>, model: &str, is_sidechain: bool, usage: Usage) {
        let key = id.map(hash_id);
        if let Some(key) = key {
            if let Some(previous) = self.seen_requests.get(&key).cloned() {
                self.subtract_usage(Usage {
                    input: previous.input,
                    output: previous.output,
                    cache_read: previous.cache_read,
                    cache_creation: previous.cache_creation,
                });
                self.add_usage(usage);
                if previous.model != model {
                    self.decrement_model(&previous.model);
                    self.increment_model(model);
                }
                self.seen_requests.insert(
                    key,
                    SeenRequest {
                        model: model.to_string(),
                        input: usage.input,
                        output: usage.output,
                        cache_read: usage.cache_read,
                        cache_creation: usage.cache_creation,
                    },
                );
                if !is_sidechain {
                    let context = usage.context();
                    if self.last_main_request == Some(key) {
                        self.context_tokens = context;
                    }
                    if context > self.peak_context_tokens {
                        self.peak_context_tokens = context;
                    }
                }
                return;
            }
        }

        self.requests = self.requests.saturating_add(1);
        self.add_usage(usage);
        self.increment_model(model);

        if let Some(key) = key {
            if self.seen_requests.len() >= MAX_TRACKED_MESSAGE_IDS {
                while self.seen_requests.len() >= MAX_TRACKED_MESSAGE_IDS {
                    let Some(oldest) = self.seen_order.pop_front() else {
                        break;
                    };
                    self.seen_requests.remove(&oldest);
                }
            }
            self.seen_requests.insert(
                key,
                SeenRequest {
                    model: model.to_string(),
                    input: usage.input,
                    output: usage.output,
                    cache_read: usage.cache_read,
                    cache_creation: usage.cache_creation,
                },
            );
            self.seen_order.push_back(key);
        }

        if !is_sidechain {
            let context = usage.context();
            self.context_tokens = context;
            if context > self.peak_context_tokens {
                self.peak_context_tokens = context;
            }
            self.last_main_request = key;
        }
    }

    fn add_usage(&mut self, usage: Usage) {
        self.input_tokens = self.input_tokens.saturating_add(usage.input);
        self.output_tokens = self.output_tokens.saturating_add(usage.output);
        self.cache_read_tokens = self.cache_read_tokens.saturating_add(usage.cache_read);
        self.cache_creation_tokens = self
            .cache_creation_tokens
            .saturating_add(usage.cache_creation);
    }

    fn subtract_usage(&mut self, usage: Usage) {
        self.input_tokens = self.input_tokens.saturating_sub(usage.input);
        self.output_tokens = self.output_tokens.saturating_sub(usage.output);
        self.cache_read_tokens = self.cache_read_tokens.saturating_sub(usage.cache_read);
        self.cache_creation_tokens = self
            .cache_creation_tokens
            .saturating_sub(usage.cache_creation);
    }

    fn increment_model(&mut self, model: &str) {
        *self.models.entry(model.to_string()).or_insert(0) += 1;
    }

    fn decrement_model(&mut self, model: &str) {
        if let Some(count) = self.models.get_mut(model) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.models.remove(model);
            }
        }
    }
}

/// Structured handoff rendered for the next session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handoff {
    /// Rendered handoff text.
    pub text: String,
}

/// Build a short factual handoff from transcript state.
///
/// Returns `None` when there is no real user prompt, or when there is neither
/// an edited file nor an assistant reply. The returned text never exceeds
/// `max_chars` characters and is always cut on a UTF-8 character boundary.
/// Redaction is the caller's responsibility.
pub fn build_handoff(
    state: &TranscriptState,
    project_root: &Path,
    max_chars: usize,
) -> Option<String> {
    let prompts: Vec<String> = state
        .recent_prompts
        .iter()
        .rev()
        .take(HANDOFF_PROMPTS)
        .rev()
        .map(|prompt| single_line(prompt))
        .filter(|prompt| !prompt.is_empty())
        .map(|prompt| truncate_chars(&prompt, PROMPT_MAX_CHARS))
        .collect();
    if prompts.is_empty() {
        return None;
    }

    let has_edits = !state.edited_files.is_empty();
    let reply = state
        .last_assistant_text
        .as_deref()
        .map(single_line)
        .filter(|reply| !reply.is_empty());
    if !has_edits && reply.is_none() {
        return None;
    }

    let mut text = String::new();
    // Requests below may already show an instruction in full.
    let instructions: Vec<&String> = state
        .instructions
        .iter()
        .filter(|instruction| !prompts.iter().any(|prompt| prompt.contains(*instruction)))
        .collect();
    if !instructions.is_empty() {
        text.push_str("Said by the user in the previous session, meant to hold from then on:");
        for instruction in instructions {
            text.push_str("\n- ");
            text.push_str(&single_line(instruction));
        }
        text.push('\n');
    }
    text.push_str("Previous session (facts from its transcript; may be outdated):");
    for prompt in prompts {
        text.push_str("\n- Asked: ");
        text.push_str(&prompt);
    }

    if has_edits {
        let total = state.edited_files.len();
        let skip = total.saturating_sub(HANDOFF_MAX_FILES);
        let shown: Vec<String> = state
            .edited_files
            .iter()
            .skip(skip)
            .map(|path| single_line(&relative_to_root(path, project_root)))
            .collect();
        text.push_str("\n- Edited: ");
        text.push_str(&shown.join(", "));
        let more = total.saturating_sub(shown.len());
        if more > 0 {
            text.push_str(&format!(" (+{more} more)"));
        }
    }

    if let Some(reply) = reply {
        text.push_str("\n- Last reply: ");
        text.push_str(&truncate_chars(&reply, HANDOFF_REPLY_MAX_CHARS));
    }

    let text = truncate_chars(&text, max_chars);
    if text.is_empty() {
        None
    } else {
        Some(Handoff { text }.text)
    }
}

fn json_u64(value: Option<&Value>) -> u64 {
    value.and_then(Value::as_u64).unwrap_or(0)
}

/// Extract assistant text and edited file paths from message content.
fn assistant_content(message: &Map<String, Value>) -> (String, Vec<String>) {
    let mut texts = Vec::new();
    let mut files = Vec::new();
    match message.get("content") {
        Some(Value::String(text)) => texts.push(text.clone()),
        Some(Value::Array(blocks)) => {
            for block in blocks {
                let Some(block) = block.as_object() else {
                    continue;
                };
                match block.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        if let Some(text) = block.get("text").and_then(Value::as_str) {
                            texts.push(text.to_string());
                        }
                    }
                    Some("tool_use") => {
                        let Some(name) = block.get("name").and_then(Value::as_str) else {
                            continue;
                        };
                        if !EDIT_TOOL_NAMES.contains(&name) {
                            continue;
                        }
                        let Some(input) = block.get("input").and_then(Value::as_object) else {
                            continue;
                        };
                        let path = input
                            .get("file_path")
                            .and_then(Value::as_str)
                            .or_else(|| input.get("notebook_path").and_then(Value::as_str))
                            .map(str::trim)
                            .filter(|path| !path.is_empty());
                        if let Some(path) = path {
                            files.push(path.to_string());
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    let text = single_line(&texts.join("\n"));
    (text, files)
}

/// Extract only user-authored text blocks, ignoring tool results.
fn user_text(message: &Map<String, Value>) -> String {
    let mut parts = Vec::new();
    match message.get("content") {
        Some(Value::String(text)) => parts.push(text.as_str()),
        Some(Value::Array(blocks)) => {
            for block in blocks {
                let Some(block) = block.as_object() else {
                    continue;
                };
                if block.get("type").and_then(Value::as_str) == Some("text") {
                    if let Some(text) = block.get("text").and_then(Value::as_str) {
                        parts.push(text);
                    }
                }
            }
        }
        _ => {}
    }
    parts.join("\n")
}

/// Remove every complete `<system-reminder>...</system-reminder>` block.
fn strip_system_reminders(text: &str) -> String {
    const OPEN: &str = "<system-reminder>";
    const CLOSE: &str = "</system-reminder>";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(OPEN) {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + OPEN.len()..];
        if let Some(end) = after_open.find(CLOSE) {
            rest = &after_open[end + CLOSE.len()..];
        } else {
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

/// Collapse all whitespace to single spaces and trim.
fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Sentences of a prompt that carry an instruction marker as whole words.
fn standing_instructions(prompt: &str) -> Vec<String> {
    if prompt.chars().count() > INSTRUCTION_PROMPT_MAX_CHARS {
        return Vec::new();
    }
    prompt
        .lines()
        .flat_map(|line| line.split_inclusive(['.', '!', '?', ';']))
        .fold(Vec::<String>::new(), |mut sentences, part| {
            // `a.rs` and `v1.2` are not sentence ends.
            match sentences.last_mut() {
                Some(last) if last.ends_with('.') && !part.starts_with(char::is_whitespace) => {
                    last.push_str(part);
                }
                _ => sentences.push(part.to_string()),
            }
            sentences
        })
        .into_iter()
        .map(|sentence| single_line(&sentence))
        .filter(|sentence| {
            if sentence.ends_with('?') || sentence.chars().count() > INSTRUCTION_MAX_CHARS {
                return false;
            }
            let words: String = sentence
                .to_lowercase()
                .chars()
                .map(|ch| if ch.is_alphanumeric() { ch } else { ' ' })
                .collect();
            let words = format!(" {} ", single_line(&words));
            INSTRUCTION_MARKERS
                .iter()
                .any(|marker| words.contains(&format!(" {marker} ")))
        })
        .collect()
}

/// Keep the start and the end of a text that is over `max_chars`.
fn shorten_middle(text: &str, max_chars: usize, tail_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let tail: String = text.chars().skip(count - tail_chars).collect();
    format!(
        "{} … {tail}",
        truncate_chars(text, max_chars - tail_chars - 3)
    )
}

/// Truncate to at most `max_chars` characters, never splitting UTF-8.
fn truncate_chars(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((index, _)) => text[..index].to_string(),
        None => text.to_string(),
    }
}

/// 64-bit FNV-1a hash of a message id.
fn hash_id(id: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in id.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Render `path` relative to `project_root` with `/` separators when possible.
fn relative_to_root(path: &str, project_root: &Path) -> String {
    if let Ok(relative) = Path::new(path).strip_prefix(project_root) {
        let joined = relative
            .components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        if !joined.is_empty() {
            return joined;
        }
    }

    let normalized_path = path.replace('\\', "/");
    let normalized_root = project_root.to_string_lossy().replace('\\', "/");
    let root_trimmed = normalized_root.trim_end_matches('/');
    if !root_trimmed.is_empty() {
        if let Some(rest) = normalized_path.strip_prefix(root_trimmed) {
            if let Some(relative) = rest.strip_prefix('/') {
                if !relative.is_empty() {
                    return relative.to_string();
                }
            }
        }
    }
    normalized_path
        .strip_prefix("./")
        .unwrap_or(&normalized_path)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::path::PathBuf;
    use std::time::Instant;
    use tempfile::tempdir;

    fn assistant_line(
        id: &str,
        model: &str,
        input: u64,
        output: u64,
        read: u64,
        creation: u64,
    ) -> String {
        json!({
            "type": "assistant",
            "isSidechain": false,
            "message": {
                "id": id,
                "model": model,
                "usage": {
                    "input_tokens": input,
                    "output_tokens": output,
                    "cache_read_input_tokens": read,
                    "cache_creation_input_tokens": creation
                },
                "content": [{"type": "text", "text": format!("reply {id}")}]
            }
        })
        .to_string()
    }

    fn user_line(text: &str) -> String {
        json!({
            "type": "user",
            "isMeta": false,
            "message": {"content": text}
        })
        .to_string()
    }

    fn content_line(content: Value) -> String {
        json!({
            "type": "assistant",
            "isSidechain": false,
            "message": {
                "id": "msg_content",
                "model": "m",
                "usage": {
                    "input_tokens": 1,
                    "output_tokens": 1,
                    "cache_read_input_tokens": 0,
                    "cache_creation_input_tokens": 0
                },
                "content": content
            }
        })
        .to_string()
    }

    fn write_lines(path: &Path, lines: &[String]) {
        let mut content = lines.join("\n");
        content.push('\n');
        fs::write(path, content).unwrap();
    }

    fn append(path: &Path, content: &str) {
        let mut file = OpenOptions::new().append(true).open(path).unwrap();
        file.write_all(content.as_bytes()).unwrap();
    }

    fn parse(lines: &[String]) -> (TranscriptState, PathBuf, tempfile::TempDir) {
        let dir = tempdir().unwrap();
        let path = dir.path().join("transcript.jsonl");
        write_lines(&path, lines);
        let mut state = TranscriptState::default();
        state.update_from_file(&path).unwrap();
        (state, path, dir)
    }

    #[test]
    fn split_messages_count_once_and_last_usage_wins() {
        let first = assistant_line("msg_1", "claude-sonnet", 3, 50, 1000, 200);
        let mut second_value: Value = serde_json::from_str(&first).unwrap();
        second_value["message"]["usage"]["output_tokens"] = json!(80);
        second_value["message"]["content"] = json!([{"type": "text", "text": "final"}]);
        let second = second_value.to_string();
        let (state, _, _) = parse(&[first, second]);
        assert_eq!(state.requests, 1);
        assert_eq!(state.input_tokens, 3);
        assert_eq!(state.output_tokens, 80);
        assert_eq!(state.cache_read_tokens, 1000);
        assert_eq!(state.cache_creation_tokens, 200);
        assert_eq!(state.context_tokens, 1203);
        assert_eq!(state.peak_context_tokens, 1203);
        assert_eq!(state.models.get("claude-sonnet"), Some(&1));
        assert_eq!(state.last_assistant_text.as_deref(), Some("final"));
        assert_eq!(
            state.weighted_tokens(),
            3.0 + 200.0 * 1.25 + 1000.0 * 0.1 + 80.0 * 5.0
        );
    }

    #[test]
    fn replayed_messages_never_count_twice_and_do_not_regress_context() {
        let older = assistant_line("msg_old", "m1", 10, 20, 100, 50);
        let newer = assistant_line("msg_new", "m2", 20, 30, 200, 60);
        let replay = assistant_line("msg_old", "m1", 10, 20, 100, 50);
        let (state, _, _) = parse(&[older, newer, replay]);
        assert_eq!(state.requests, 2);
        assert_eq!(state.input_tokens, 30);
        assert_eq!(state.output_tokens, 50);
        assert_eq!(state.cache_read_tokens, 300);
        assert_eq!(state.cache_creation_tokens, 110);
        assert_eq!(state.context_tokens, 280);
        assert_eq!(state.peak_context_tokens, 280);
        assert_eq!(state.models.get("m1"), Some(&1));
        assert_eq!(state.models.get("m2"), Some(&1));
    }

    #[test]
    fn partial_last_line_is_processed_on_next_call() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let line1 = user_line("hello");
        let line2 = assistant_line("msg_a", "m", 5, 7, 11, 13);
        let line3 = assistant_line("msg_b", "m", 2, 4, 6, 8);
        let split_at = line3.len() / 2;
        fs::write(&path, format!("{line1}\n{line2}\n{}", &line3[..split_at])).unwrap();

        let mut state = TranscriptState::default();
        state.update_from_file(&path).unwrap();
        assert_eq!(state.requests, 1);
        assert_eq!(state.recent_prompts, vec!["hello"]);
        assert_eq!(state.offset, (line1.len() + line2.len() + 2) as u64);

        append(&path, &format!("{}\n", &line3[split_at..]));
        state.update_from_file(&path).unwrap();
        assert_eq!(state.requests, 2);
        assert_eq!(state.output_tokens, 11);
        assert_eq!(state.context_tokens, 16);
        assert_eq!(
            state.offset,
            (line1.len() + line2.len() + line3.len() + 3) as u64
        );

        // Reading again with no new data is a no-op.
        state.update_from_file(&path).unwrap();
        assert_eq!(state.requests, 2);
    }

    #[test]
    fn shrinking_file_resets_state() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        write_lines(
            &path,
            &[
                assistant_line("msg_1", "m", 10, 10, 0, 0),
                assistant_line("msg_2", "m", 10, 10, 0, 0),
            ],
        );
        let mut state = TranscriptState::default();
        state.update_from_file(&path).unwrap();
        assert_eq!(state.requests, 2);

        write_lines(&path, &[assistant_line("msg_3", "m", 1, 2, 3, 4)]);
        state.update_from_file(&path).unwrap();
        assert_eq!(state.requests, 1);
        assert_eq!(state.input_tokens, 1);
        assert_eq!(state.output_tokens, 2);
        assert_eq!(state.context_tokens, 8);
        assert!(state.models.get("m") == Some(&1));
        assert!(state.recent_prompts.is_empty());
    }

    #[test]
    fn sidechains_count_towards_totals_but_not_context_or_handoff() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let side_user = json!({
            "type": "user",
            "isSidechain": true,
            "message": {"content": "subagent prompt"}
        })
        .to_string();
        let side_assistant = json!({
            "type": "assistant",
            "isSidechain": true,
            "message": {
                "id": "msg_side",
                "model": "sub",
                "usage": {
                    "input_tokens": 7,
                    "output_tokens": 9,
                    "cache_read_input_tokens": 11,
                    "cache_creation_input_tokens": 13
                },
                "content": [
                    {"type": "text", "text": "side reply"},
                    {"type": "tool_use", "id": "t1", "name": "Edit", "input": {"file_path": root.join("side.rs").to_string_lossy()}}
                ]
            }
        })
        .to_string();
        let main_user = user_line("real prompt");
        let main_assistant = assistant_line("msg_main", "main", 5, 6, 7, 8);
        let (state, _, _) = parse(&[side_user, side_assistant, main_user, main_assistant]);
        assert_eq!(state.requests, 2);
        assert_eq!(state.input_tokens, 12);
        assert_eq!(state.output_tokens, 15);
        assert_eq!(state.cache_read_tokens, 18);
        assert_eq!(state.cache_creation_tokens, 21);
        assert_eq!(state.models.get("sub"), Some(&1));
        assert_eq!(state.models.get("main"), Some(&1));
        assert_eq!(state.recent_prompts, vec!["real prompt"]);
        assert!(state.edited_files.is_empty());
        assert_eq!(state.last_assistant_text.as_deref(), Some("reply msg_main"));
        assert_eq!(state.context_tokens, 20);
        assert_eq!(state.peak_context_tokens, 20);
    }

    #[test]
    fn user_prompt_filters_and_reminder_stripping() {
        let meta =
            json!({"type": "user", "isMeta": true, "message": {"content": "meta"}}).to_string();
        let tool_only = json!({
            "type": "user",
            "message": {"content": [{"type": "tool_result", "tool_use_id": "t", "content": "ok"}]}
        })
        .to_string();
        let noisy = [
            "<system-reminder>secret</system-reminder>",
            "<command-name>/clear</command-name>",
            "<local-command-stdout>x</local-command-stdout>",
            "<task-notification>done</task-notification>",
            "Caveat: The messages below were generated.",
            "[Request interrupted by user]",
        ]
        .into_iter()
        .map(|text| json!({"type": "user", "message": {"content": text}}).to_string());
        let blocks = json!({
            "type": "user",
            "message": {"content": [
                {"type": "text", "text": "<system-reminder>hidden</system-reminder> Fix  the\n bug "},
                {"type": "tool_result", "tool_use_id": "t", "content": "noise"}
            ]}
        })
        .to_string();
        let mut lines = vec![meta, tool_only];
        lines.extend(noisy);
        lines.push(blocks);
        let (state, _, _) = parse(&lines);
        assert_eq!(state.recent_prompts, vec!["Fix the bug"]);
    }

    #[test]
    fn recent_prompts_keep_last_four_with_start_and_end() {
        let long = format!("{}END", "ş".repeat(900));
        let lines: Vec<String> = [long.as_str(), "p2", "p3", "p4"]
            .into_iter()
            .map(user_line)
            .collect();
        let (mut state, _, _) = parse(&lines);
        assert_eq!(state.recent_prompts.len(), 4);
        assert_eq!(state.recent_prompts[0].chars().count(), 600);
        assert!(state.recent_prompts[0].ends_with("END"));
        assert_eq!(&state.recent_prompts[1..], &["p2", "p3", "p4"]);
        state.last_assistant_text = Some("done".into());
        let handoff = build_handoff(&state, Path::new("C:/proj"), 1000).unwrap();
        assert!(!handoff.contains(&long));
        assert!(handoff.contains("- Asked: p2\n- Asked: p3\n- Asked: p4"));
    }

    #[test]
    fn edits_are_collected_from_all_edit_tools_unique_and_bounded() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let mut blocks = Vec::new();
        for index in 0..22 {
            let tool = match index % 4 {
                0 => "Edit",
                1 => "Write",
                2 => "MultiEdit",
                _ => "NotebookEdit",
            };
            let key = if tool == "NotebookEdit" {
                "notebook_path"
            } else {
                "file_path"
            };
            let mut input = Map::new();
            input.insert(
                key.to_string(),
                json!(root.join(format!("src/f{index}.rs")).to_string_lossy()),
            );
            blocks.push(json!({"type": "tool_use", "id": format!("t{index}"), "name": tool, "input": input}));
        }
        blocks.push(
            json!({"type": "tool_use", "id": "bash", "name": "Bash", "input": {"command": "rm"}}),
        );
        let content = Value::Array(blocks);
        let lines = vec![
            user_line("edit stuff"),
            json!({
                "type": "assistant",
                "isSidechain": false,
                "message": {"id": "msg_e", "model": "m", "usage": {"input_tokens": 1}, "content": content}
            })
            .to_string(),
            level_text_edit(root),
        ];
        let (state, _, _) = parse(&lines);
        assert_eq!(state.edited_files.len(), 20);
        assert_eq!(
            state.edited_files.first().unwrap(),
            &root.join("src/f3.rs").to_string_lossy()
        );
        assert_eq!(
            state.edited_files.last().unwrap(),
            &root.join("src/a.rs").to_string_lossy()
        );
        let handoff = build_handoff(&state, root, 4096).unwrap();
        assert!(handoff.contains("- Edited: src/f13.rs"), "{handoff}");
        assert!(handoff.contains("(+10 more)"), "{handoff}");
        assert!(!handoff.contains("f12.rs"), "{handoff}");
        assert!(handoff.contains("src/a.rs"), "{handoff}");
        assert!(
            !handoff.contains(&root.to_string_lossy().to_string()),
            "{handoff}"
        );
    }

    fn level_text_edit(root: &Path) -> String {
        json!({
            "type": "assistant",
            "isSidechain": false,
            "message": {
                "id": "msg_edit_final",
                "model": "m",
                "usage": {"input_tokens": 1},
                "content": [
                    {"type": "tool_use", "id": "final", "name": "Edit", "input": {"file_path": root.join("src/a.rs").to_string_lossy()}}
                ]
            }
        })
        .to_string()
    }

    #[test]
    fn malformed_and_unknown_lines_are_ignored() {
        let valid = assistant_line("msg_ok", "m", 1, 2, 3, 4);
        let lines = vec![
            "not json at all".to_string(),
            "{[]}".to_string(),
            "42".to_string(),
            json!({"type": "progress", "whatever": true}).to_string(),
            json!({"type": "assistant", "message": {"id": 5, "usage": "bad"}}).to_string(),
            json!({"type": "assistant", "message": {"id": "msg_no_usage", "model": "x", "content": "hello"}}).to_string(),
            json!({"type": "user", "message": {"content": 42}}).to_string(),
            json!({"type": "system", "subtype": "compact_boundary"}).to_string(),
            valid.clone(),
        ];
        let (state, path, _dir) = parse(&lines);
        assert_eq!(state.requests, 1);
        assert_eq!(state.input_tokens, 1);
        assert_eq!(state.output_tokens, 2);
        let expected_len: usize = lines.iter().map(|l| l.len() + 1).sum();
        assert_eq!(state.offset as usize, expected_len);
        assert_eq!(fs::metadata(&path).unwrap().len() as usize, expected_len);
    }

    #[test]
    fn last_assistant_text_is_truncated_at_char_boundary() {
        let text = "ğ".repeat(900);
        let line = content_line(json!([{"type": "text", "text": text}]));
        let (state, _, _) = parse(&[user_line("hi"), line]);
        let stored = state.last_assistant_text.unwrap();
        assert_eq!(stored.chars().count(), 700);
        assert!(stored.chars().all(|ch| ch == 'ğ'));
    }

    #[test]
    fn standing_instructions_outlive_the_last_prompts() {
        let lines: Vec<String> = [
            "Fix a.rs first. From now on, name test files spec_x.rs. Thanks!",
            "Bundan sonra yorumları Türkçe yaz; testleri çalıştır.",
            "why does this never finish?",
            "p4",
            "p5",
            "p6",
            "p7",
        ]
        .into_iter()
        .map(user_line)
        .collect();
        let (mut state, _, _) = parse(&lines);
        assert_eq!(
            state.instructions,
            vec![
                "From now on, name test files spec_x.rs.",
                "Bundan sonra yorumları Türkçe yaz;"
            ]
        );
        state.last_assistant_text = Some("done".into());
        let handoff = build_handoff(&state, Path::new("C:/proj"), 2000).unwrap();
        assert!(handoff.contains("then on:\n- From now on, name test files spec_x.rs."));
        // Pasted material is not searched for instructions.
        assert!(standing_instructions(&"You must always obey. ".repeat(300)).is_empty());
    }

    #[test]
    fn handoff_none_rules_and_format() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let mut state = TranscriptState::default();
        assert!(build_handoff(&state, root, 1000).is_none());

        state.last_assistant_text = Some("did something".into());
        assert!(build_handoff(&state, root, 1000).is_none());

        state.recent_prompts = vec!["fix it".into()];
        state.last_assistant_text = None;
        assert!(build_handoff(&state, root, 1000).is_none());

        state.recent_prompts = vec!["older".into(), "newer".into()];
        state.edited_files = vec![
            root.join("src/a.rs").to_string_lossy().to_string(),
            root.join("src/b.rs").to_string_lossy().to_string(),
        ];
        state.last_assistant_text = Some("line one\nline two".into());
        let handoff = build_handoff(&state, root, 1000).unwrap();
        assert_eq!(
            handoff,
            "Previous session (facts from its transcript; may be outdated):\n\
             - Asked: older\n\
             - Asked: newer\n\
             - Edited: src/a.rs, src/b.rs\n\
             - Last reply: line one line two"
        );
    }

    #[test]
    fn handoff_never_exceeds_max_chars_or_splits_utf8() {
        let state = TranscriptState {
            recent_prompts: vec!["Şu dosyayı düzelt: ğüşiöç".repeat(10)],
            edited_files: vec!["D:\\proje\\src\\ğüş.rs".into()],
            last_assistant_text: Some("Çok uzun bir yanıt: ğüşiöç".repeat(50)),
            ..Default::default()
        };
        for limit in [0, 1, 5, 17, 64, 100, 200, 333, 1000] {
            if let Some(text) = build_handoff(&state, Path::new("D:\\proje"), limit) {
                assert!(text.chars().count() <= limit, "limit {limit}: {text:?}");
                assert!(std::str::from_utf8(text.as_bytes()).is_ok());
            }
        }
        let full = build_handoff(&state, Path::new("D:\\proje"), 10_000).unwrap();
        assert!(full.contains("src/ğüş.rs"));
        assert!(full.contains("- Last reply: "));
        assert!(full.chars().count() < 10_000);
        let reply_line = full
            .lines()
            .find(|l| l.starts_with("- Last reply: "))
            .unwrap();
        assert_eq!(
            reply_line
                .trim_start_matches("- Last reply: ")
                .chars()
                .count(),
            400
        );
    }

    #[test]
    fn handoff_omits_edited_when_only_reply_and_vice_versa() {
        let mut state = TranscriptState {
            recent_prompts: vec!["hi".into()],
            last_assistant_text: Some("hello there".into()),
            ..Default::default()
        };
        let handoff = build_handoff(&state, Path::new("/proj"), 500).unwrap();
        assert!(!handoff.contains("- Edited:"));
        assert!(handoff.contains("- Last reply: hello there"));

        state.last_assistant_text = None;
        state.edited_files = vec!["/proj/x.rs".into()];
        let handoff = build_handoff(&state, Path::new("/proj"), 500).unwrap();
        assert!(handoff.contains("- Edited: x.rs"));
        assert!(!handoff.contains("- Last reply:"));
    }

    #[test]
    fn serialization_round_trip_preserves_dedupe() {
        let line = assistant_line("msg_1", "m", 1, 2, 3, 4);
        let (state, file, _dir) = parse(std::slice::from_ref(&line));
        let json = serde_json::to_string(&state).unwrap();
        let mut restored: TranscriptState = serde_json::from_str(&json).unwrap();
        restored.update_from_file(&file).unwrap();
        assert_eq!(restored.requests, 1);
        assert_eq!(restored.input_tokens, 1);
        // A replayed line appended after restore still dedupes via the
        // persisted bookkeeping.
        append(&file, &format!("{line}\n"));
        restored.update_from_file(&file).unwrap();
        assert_eq!(restored.requests, 1);
        assert_eq!(restored.input_tokens, 1);
        assert_eq!(restored.output_tokens, 2);
    }

    #[test]
    fn dedupe_memory_is_bounded() {
        let mut state = TranscriptState::default();
        for index in 0..25_000u64 {
            let id = format!("msg_{index}");
            state.record_request(
                Some(&id),
                "m",
                false,
                Usage {
                    input: 1,
                    ..Usage::default()
                },
            );
        }
        assert_eq!(state.seen_requests.len(), MAX_TRACKED_MESSAGE_IDS);
        assert_eq!(state.seen_order.len(), MAX_TRACKED_MESSAGE_IDS);
        assert_eq!(state.requests, 25_000);
    }

    #[test]
    #[ignore = "slow size benchmark; run in release with --ignored"]
    fn parses_50mb_file_under_three_seconds_in_release() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("big.jsonl");
        let template = assistant_line(
            "msg_000000",
            "claude-sonnet-4-5-20250929",
            1200,
            350,
            80_000,
            1500,
        );
        let mut file = std::io::BufWriter::new(File::create(&path).unwrap());
        let mut written = 0usize;
        let mut index = 0usize;
        while written < 50 * 1024 * 1024 {
            let line = template.replacen("msg_000000", &format!("msg_{index:08}"), 2);
            writeln!(file, "{line}").unwrap();
            written += line.len() + 1;
            index += 1;
        }
        drop(file);
        let size = fs::metadata(&path).unwrap().len();
        assert!(size >= 50 * 1024 * 1024);

        let mut state = TranscriptState::default();
        let started = Instant::now();
        state.update_from_file(&path).unwrap();
        let elapsed = started.elapsed();
        eprintln!(
            "parsed {:.1} MB ({} requests) in {:.3} s",
            size as f64 / (1024.0 * 1024.0),
            state.requests,
            elapsed.as_secs_f64()
        );
        assert_eq!(state.requests as usize, index);
        if !cfg!(debug_assertions) {
            assert!(
                elapsed.as_secs_f64() < 3.0,
                "parsing took {:.3} s",
                elapsed.as_secs_f64()
            );
        }
    }
}
