//! Harness adapter capability manifests.
//!
//! Every claim in this registry is conservative: `Support::Supported` means
//! the mechanism is documented or was directly observed, `Support::Partial`
//! means it covers only part of the behavior or carries caveats described in
//! `notes`, `Support::Unsupported` means the harness documents no such
//! mechanism, and `Support::Unknown` means KERNEL has no verified evidence.
//! `runtime_tested` stays `false` for built-in manifests until the KERNEL
//! adapter itself has been exercised end to end against that harness.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Level of support a harness provides for a capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Support {
    Supported,
    Partial,
    Unsupported,
    Unknown,
}

impl Support {
    pub fn as_str(self) -> &'static str {
        match self {
            Support::Supported => "supported",
            Support::Partial => "partial",
            Support::Unsupported => "unsupported",
            Support::Unknown => "unknown",
        }
    }
}

impl fmt::Display for Support {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Integration mechanism a harness exposes to KERNEL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mechanism {
    Hooks,
    Plugin,
    Mcp,
    Instructions,
    Transcript,
    HttpApi,
}

impl Mechanism {
    pub fn as_str(self) -> &'static str {
        match self {
            Mechanism::Hooks => "hooks",
            Mechanism::Plugin => "plugin",
            Mechanism::Mcp => "mcp",
            Mechanism::Instructions => "instructions",
            Mechanism::Transcript => "transcript",
            Mechanism::HttpApi => "http_api",
        }
    }
}

impl fmt::Display for Mechanism {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How thoroughly a manifest's claims were verified.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verification {
    DocumentationVerified,
    Preview,
    NotVerified,
}

impl Verification {
    pub fn as_str(self) -> &'static str {
        match self {
            Verification::DocumentationVerified => "documentation_verified",
            Verification::Preview => "preview",
            Verification::NotVerified => "not_verified",
        }
    }
}

impl fmt::Display for Verification {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Enforcement and observation capabilities of a harness integration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub observe_events: Support,
    pub block_tool_calls: Support,
    pub modify_tool_input: Support,
    pub inject_context: Support,
    pub pre_compact: Support,
    pub transcript_access: Support,
}

impl Default for Capabilities {
    fn default() -> Self {
        Self {
            observe_events: Support::Unknown,
            block_tool_calls: Support::Unknown,
            modify_tool_input: Support::Unknown,
            inject_context: Support::Unknown,
            pre_compact: Support::Unknown,
            transcript_access: Support::Unknown,
        }
    }
}

/// MCP client support advertised by a harness.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpSupport {
    pub client: Support,
    pub transports: Vec<String>,
    pub config_hint: String,
}

impl Default for McpSupport {
    fn default() -> Self {
        Self {
            client: Support::Unknown,
            transports: Vec::new(),
            config_hint: String::new(),
        }
    }
}

/// Declared integration surface of one harness adapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterManifest {
    pub id: String,
    pub display_name: String,
    pub verification: Verification,
    pub runtime_tested: bool,
    pub mechanisms: Vec<Mechanism>,
    pub capabilities: Capabilities,
    pub mcp: McpSupport,
    pub instruction_files: Vec<String>,
    pub hook_config_paths: Vec<String>,
    pub transcript_locations: Vec<String>,
    pub notes: String,
    pub docs: Vec<String>,
    pub checked_on: String,
}

const CHECKED_ON: &str = "2026-12-18";

fn text(value: &str) -> String {
    value.to_string()
}

fn list(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

fn capabilities(
    observe_events: Support,
    block_tool_calls: Support,
    modify_tool_input: Support,
    inject_context: Support,
    pre_compact: Support,
    transcript_access: Support,
) -> Capabilities {
    Capabilities {
        observe_events,
        block_tool_calls,
        modify_tool_input,
        inject_context,
        pre_compact,
        transcript_access,
    }
}

fn all_supported() -> Capabilities {
    capabilities(
        Support::Supported,
        Support::Supported,
        Support::Supported,
        Support::Supported,
        Support::Supported,
        Support::Supported,
    )
}

fn all_unsupported() -> Capabilities {
    capabilities(
        Support::Unsupported,
        Support::Unsupported,
        Support::Unsupported,
        Support::Unsupported,
        Support::Unsupported,
        Support::Unsupported,
    )
}

fn all_unknown() -> Capabilities {
    Capabilities::default()
}

/// Built-in capability manifests for the harnesses KERNEL knows about.
///
/// All entries were checked on 2026-12-18 against official documentation or a
/// directly observed release, and none claims `runtime_tested`.
pub fn builtin_adapters() -> Vec<AdapterManifest> {
    vec![
        AdapterManifest {
            id: text("claude-code"),
            display_name: text("Claude Code"),
            verification: Verification::DocumentationVerified,
            runtime_tested: false,
            mechanisms: vec![
                Mechanism::Hooks,
                Mechanism::Mcp,
                Mechanism::Instructions,
                Mechanism::Transcript,
            ],
            capabilities: all_supported(),
            mcp: McpSupport {
                client: Support::Supported,
                transports: list(&["stdio", "http", "sse", "ws"]),
                config_hint: text(".mcp.json"),
            },
            instruction_files: list(&[
                "CLAUDE.md",
                "CLAUDE.local.md",
                ".claude/rules/*.md",
                "AGENTS.md",
            ]),
            hook_config_paths: list(&[
                "~/.claude/settings.json",
                ".claude/settings.json",
                ".claude/settings.local.json",
            ]),
            transcript_locations: list(&["~/.claude/projects/<project>/<session>.jsonl"]),
            notes: text(
                "PreToolUse can block via permissionDecision deny and can rewrite tool input \
                 via updatedInput; additionalContext injection is documented for SessionStart, \
                 UserPromptSubmit and PostToolUse; PreCompact exists. Transcripts live under \
                 ~/.claude/projects/<project>/<session>.jsonl, but the JSONL format is internal \
                 and may change. AGENTS.md is a fallback instruction file. Documentation-verified \
                 only; runtime_tested is false.",
            ),
            docs: list(&[
                "https://code.claude.com/docs/en/hooks",
                "https://code.claude.com/docs/en/mcp",
                "https://code.claude.com/docs/en/memory",
            ]),
            checked_on: text(CHECKED_ON),
        },
        AdapterManifest {
            id: text("claude-desktop"),
            display_name: text("Claude Desktop"),
            verification: Verification::DocumentationVerified,
            runtime_tested: false,
            mechanisms: vec![
                Mechanism::Hooks,
                Mechanism::Mcp,
                Mechanism::Instructions,
                Mechanism::Transcript,
            ],
            capabilities: capabilities(
                Support::Partial,
                Support::Partial,
                Support::Partial,
                Support::Partial,
                Support::Unknown,
                Support::Partial,
            ),
            mcp: McpSupport {
                client: Support::Supported,
                transports: list(&["stdio"]),
                config_hint: text("claude_desktop_config.json"),
            },
            instruction_files: list(&["CLAUDE.md"]),
            hook_config_paths: list(&[
                "~/.claude/settings.json",
                ".claude/settings.json",
                ".claude/settings.local.json",
            ]),
            transcript_locations: list(&["~/.claude/projects/<project>/<session>.jsonl"]),
            notes: text(
                "The Code tab shares the Claude Code engine, hook system and CLAUDE.md. Hook \
                 support for Chat/Tasks is documented only for third-party Claude Desktop \
                 integrations via plugins/managed settings; standard consumer Desktop config, \
                 hook and transcript paths are NOT VERIFIED. Paths listed here are the Claude \
                 Code paths used by the Code tab, and enforcement capabilities are marked \
                 Partial accordingly.",
            ),
            docs: list(&[
                "https://code.claude.com/docs/en/desktop",
                "https://claude.com/docs/third-party/claude-desktop/hooks",
            ]),
            checked_on: text(CHECKED_ON),
        },
        AdapterManifest {
            id: text("codex"),
            display_name: text("Codex"),
            verification: Verification::DocumentationVerified,
            runtime_tested: false,
            mechanisms: vec![
                Mechanism::Hooks,
                Mechanism::Mcp,
                Mechanism::Instructions,
                Mechanism::Transcript,
            ],
            capabilities: all_supported(),
            mcp: McpSupport {
                client: Support::Supported,
                transports: list(&["stdio", "http"]),
                config_hint: text(
                    "[mcp_servers.<name>] in ~/.codex/config.toml or trusted .codex/config.toml",
                ),
            },
            instruction_files: list(&["AGENTS.md"]),
            hook_config_paths: list(&[
                ".codex/hooks.json",
                "~/.codex/hooks.json",
                ".codex/config.toml",
            ]),
            transcript_locations: list(&["~/.codex/sessions"]),
            notes: text(
                "Codex CLI and Codex Desktop share the same hook system and MCP config. \
                 Non-managed project hooks must be trusted/reviewed before they run. Tool hooks \
                 are a guardrail, not a full security boundary. Documentation-verified only; \
                 runtime_tested is false.",
            ),
            docs: list(&[
                "https://developers.openai.com/codex/hooks",
                "https://developers.openai.com/codex/extend/mcp",
                "https://developers.openai.com/codex/agent-configuration/agents-md",
            ]),
            checked_on: text(CHECKED_ON),
        },
        AdapterManifest {
            id: text("gemini-cli"),
            display_name: text("Gemini CLI"),
            verification: Verification::DocumentationVerified,
            runtime_tested: false,
            mechanisms: vec![
                Mechanism::Hooks,
                Mechanism::Mcp,
                Mechanism::Instructions,
                Mechanism::Transcript,
            ],
            capabilities: all_supported(),
            mcp: McpSupport {
                client: Support::Supported,
                transports: list(&["stdio", "sse", "http"]),
                config_hint: text("mcpServers in .gemini/settings.json"),
            },
            instruction_files: list(&["GEMINI.md"]),
            hook_config_paths: list(&[".gemini/settings.json", "~/.gemini/settings.json"]),
            transcript_locations: Vec::new(),
            notes: text(
                "Docs-based verification from the official hooks and MCP documentation; the \
                 KERNEL adapter has not been run against a live binary. BeforeTool can deny, and \
                 its hookSpecificOutput.tool_input modifies tool input; context injection, \
                 PreCompact hooks and transcript access are documented. No stable default \
                 transcript path was verified for this manifest.",
            ),
            docs: list(&[
                "https://github.com/google-gemini/gemini-cli/blob/main/docs/hooks/index.md",
                "https://github.com/google-gemini/gemini-cli/blob/main/docs/tools/mcp-server.md",
            ]),
            checked_on: text(CHECKED_ON),
        },
        AdapterManifest {
            id: text("opencode"),
            display_name: text("OpenCode"),
            verification: Verification::DocumentationVerified,
            runtime_tested: false,
            mechanisms: vec![
                Mechanism::Plugin,
                Mechanism::Mcp,
                Mechanism::Instructions,
                Mechanism::Transcript,
            ],
            capabilities: capabilities(
                Support::Supported,
                Support::Supported,
                Support::Supported,
                Support::Supported,
                Support::Supported,
                Support::Partial,
            ),
            mcp: McpSupport {
                client: Support::Supported,
                transports: list(&["stdio", "http"]),
                config_hint: text("mcp.servers in opencode.json (V2 shape)"),
            },
            instruction_files: list(&["AGENTS.md", "opencode.json"]),
            hook_config_paths: list(&[".opencode/plugins/", "~/.config/opencode/plugins/"]),
            transcript_locations: list(&["SQLite state database (no flat transcript file)"]),
            notes: text(
                "Observed against OpenCode v2.6.3. Plugin hooks support throwing in \
                 execute.before or a permission evaluate deny (blocking), input modification, \
                 context/prompt injection and a compaction hook. Transcript access is Partial: \
                 sessions are stored in SQLite rather than flat transcript files. Instructions \
                 come from AGENTS.md and the instructions field in opencode.json; MCP supports \
                 local stdio and remote http via mcp.servers in opencode.json.",
            ),
            docs: list(&[
                "https://opencode.ai/docs/build/plugins/server",
                "https://opencode.ai/docs/mcp-servers",
                "https://opencode.ai/docs/rules",
            ]),
            checked_on: text(CHECKED_ON),
        },
        AdapterManifest {
            id: text("cursor"),
            display_name: text("Cursor"),
            verification: Verification::DocumentationVerified,
            runtime_tested: false,
            mechanisms: vec![
                Mechanism::Hooks,
                Mechanism::Mcp,
                Mechanism::Instructions,
                Mechanism::Transcript,
            ],
            capabilities: capabilities(
                Support::Supported,
                Support::Supported,
                Support::Supported,
                Support::Supported,
                Support::Unsupported,
                Support::Supported,
            ),
            mcp: McpSupport {
                client: Support::Supported,
                transports: list(&["stdio", "sse", "http"]),
                config_hint: text(".cursor/mcp.json or ~/.cursor/mcp.json"),
            },
            instruction_files: list(&[".cursor/rules/*.mdc", "AGENTS.md"]),
            hook_config_paths: list(&[".cursor/hooks.json", "~/.cursor/hooks.json"]),
            transcript_locations: list(&["transcript_path passed in hook input"]),
            notes: text(
                "preToolUse can deny via permission deny; updated_input modifies tool input, \
                 except for cloud HTTP MCP calls where it is ignored; additional_context injects \
                 context. preCompact is explicitly observe-only in the docs, so pre_compact is \
                 Unsupported. Transcript access comes from the transcript_path in hook input.",
            ),
            docs: list(&[
                "https://cursor.com/docs/agent/hooks",
                "https://cursor.com/docs/context/mcp",
            ]),
            checked_on: text(CHECKED_ON),
        },
        AdapterManifest {
            id: text("windsurf"),
            display_name: text("Windsurf"),
            verification: Verification::DocumentationVerified,
            runtime_tested: false,
            mechanisms: vec![
                Mechanism::Hooks,
                Mechanism::Mcp,
                Mechanism::Instructions,
                Mechanism::Transcript,
            ],
            capabilities: capabilities(
                Support::Supported,
                Support::Supported,
                Support::Supported,
                Support::Supported,
                Support::Supported,
                Support::Partial,
            ),
            mcp: McpSupport {
                client: Support::Supported,
                transports: list(&["stdio", "http", "sse"]),
                config_hint: text(
                    ".devin/mcp_config.json (current) or ~/.codeium/windsurf/mcp_config.json (legacy)",
                ),
            },
            instruction_files: Vec::new(),
            hook_config_paths: list(&[".devin/hooks.v1.json", ".windsurf/hooks.json"]),
            transcript_locations: Vec::new(),
            notes: text(
                "Current official docs describe Devin Local hooks; legacy Cascade hooks differ \
                 and only support blocking pre-hooks. updatedInput, additionalContext and \
                 PreCompact refer to the current hook surface, and the legacy surface caveat \
                 applies. Transcript access is Partial. Documentation-verified only.",
            ),
            docs: list(&[
                "https://docs.windsurf.com/windsurf/cascade/hooks",
                "https://docs.windsurf.com/windsurf/cascade/mcp",
            ]),
            checked_on: text(CHECKED_ON),
        },
        AdapterManifest {
            id: text("copilot"),
            display_name: text("GitHub Copilot"),
            verification: Verification::Preview,
            runtime_tested: false,
            mechanisms: vec![
                Mechanism::Hooks,
                Mechanism::Mcp,
                Mechanism::Instructions,
            ],
            capabilities: capabilities(
                Support::Supported,
                Support::Partial,
                Support::Partial,
                Support::Supported,
                Support::Partial,
                Support::Partial,
            ),
            mcp: McpSupport {
                client: Support::Supported,
                transports: list(&["stdio", "http", "sse"]),
                config_hint: text(".mcp.json (workspace) or ~/.copilot/mcp-config.json"),
            },
            instruction_files: Vec::new(),
            hook_config_paths: list(&[".github/hooks/*.json", ".github/copilot/settings.json"]),
            transcript_locations: Vec::new(),
            notes: text(
                "Hooks are Preview. preToolUse can deny via permissionDecision; command \
                 preToolUse hooks fail closed on crash/nonzero exit, while timeouts fail open. \
                 modifiedArgs support is Partial. Transcript access is Partial because the exact \
                 default transcript path is NOT VERIFIED. additionalContext injection is \
                 Supported.",
            ),
            docs: list(&[
                "https://code.visualstudio.com/docs/agent-customization/hooks",
                "https://docs.github.com/en/copilot/reference/hooks-reference",
            ]),
            checked_on: text(CHECKED_ON),
        },
        AdapterManifest {
            id: text("cline"),
            display_name: text("Cline"),
            verification: Verification::DocumentationVerified,
            runtime_tested: false,
            mechanisms: vec![
                Mechanism::Plugin,
                Mechanism::Hooks,
                Mechanism::Mcp,
                Mechanism::Instructions,
            ],
            capabilities: capabilities(
                Support::Supported,
                Support::Supported,
                Support::Supported,
                Support::Supported,
                Support::Unsupported,
                Support::Unknown,
            ),
            mcp: McpSupport {
                client: Support::Supported,
                transports: list(&["stdio", "streamableHttp"]),
                config_hint: text(
                    "~/.cline/data/settings/cline_mcp_settings.json (set type streamableHttp explicitly)",
                ),
            },
            instruction_files: list(&[".clinerules/", ".cline/rules/", "AGENTS.md"]),
            hook_config_paths: Vec::new(),
            transcript_locations: Vec::new(),
            notes: text(
                "File hooks are verified mainly for PreToolUse (cancel blocks); richer beforeTool \
                 blocking and input replacement come from Cline SDK plugins (throw/skip, \
                 replacement input, appendContext). PreCompact is Unsupported and transcript \
                 access is Unknown. For MCP, remote servers must set type streamableHttp \
                 explicitly.",
            ),
            docs: list(&[
                "https://docs.cline.bot/sdk/plugins",
                "https://docs.cline.bot/mcp/adding-and-configuring-servers",
            ]),
            checked_on: text(CHECKED_ON),
        },
        AdapterManifest {
            id: text("roo-code"),
            display_name: text("Roo Code"),
            verification: Verification::DocumentationVerified,
            runtime_tested: false,
            mechanisms: vec![Mechanism::Mcp, Mechanism::Instructions],
            capabilities: capabilities(
                Support::Unknown,
                Support::Unsupported,
                Support::Unsupported,
                Support::Unsupported,
                Support::Unsupported,
                Support::Unsupported,
            ),
            mcp: McpSupport {
                client: Support::Supported,
                transports: list(&["stdio", "sse", "http"]),
                config_hint: text(".roo/mcp.json"),
            },
            instruction_files: list(&[".roo/rules/", "AGENTS.md"]),
            hook_config_paths: Vec::new(),
            transcript_locations: Vec::new(),
            notes: text(
                "The Roo Code extension was shut down on 2026-05-15 and its repository is \
                 archived. No lifecycle hook system is documented; only MCP and instruction \
                 files are available. Event observation is Unknown because no hook mechanism \
                 exists to deliver events.",
            ),
            docs: list(&["https://docs.roocode.com/features/mcp/using-mcp-in-roo"]),
            checked_on: text(CHECKED_ON),
        },
        AdapterManifest {
            id: text("kilo-code"),
            display_name: text("Kilo Code"),
            verification: Verification::DocumentationVerified,
            runtime_tested: false,
            mechanisms: vec![
                Mechanism::Plugin,
                Mechanism::Mcp,
                Mechanism::Instructions,
            ],
            capabilities: capabilities(
                Support::Supported,
                Support::Supported,
                Support::Supported,
                Support::Partial,
                Support::Supported,
                Support::Unknown,
            ),
            mcp: McpSupport {
                client: Support::Supported,
                transports: list(&["local", "remote"]),
                config_hint: text("mcp key in kilo.json / kilo.jsonc"),
            },
            instruction_files: list(&["AGENTS.md"]),
            hook_config_paths: list(&[".kilo/plugin/", "~/.config/kilo/plugin/"]),
            transcript_locations: Vec::new(),
            notes: text(
                "New CLI-based Kilo Code extension. Plugin hooks can block by throwing in \
                 tool.execute.before and can modify tool input; context injection is Partial via \
                 chat/system transform hooks; pre-compact hooks are experimental; transcript \
                 access is Unknown.",
            ),
            docs: list(&[
                "https://kilo.ai/docs/automate/extending/plugins",
                "https://kilocode.ai/docs/automate/mcp/using-in-kilo-code",
            ]),
            checked_on: text(CHECKED_ON),
        },
        AdapterManifest {
            id: text("antigravity"),
            display_name: text("Google Antigravity"),
            verification: Verification::DocumentationVerified,
            runtime_tested: false,
            mechanisms: vec![
                Mechanism::Hooks,
                Mechanism::Mcp,
                Mechanism::Instructions,
                Mechanism::Transcript,
            ],
            capabilities: capabilities(
                Support::Supported,
                Support::Supported,
                Support::Supported,
                Support::Supported,
                Support::Unknown,
                Support::Supported,
            ),
            mcp: McpSupport {
                client: Support::Supported,
                transports: list(&["stdio", "streamable-http"]),
                config_hint: text(
                    ".agents/mcp_config.json or ~/.gemini/config/mcp_config.json (no legacy SSE)",
                ),
            },
            instruction_files: list(&["AGENTS.md", "GEMINI.md", ".agents/rules/*.md"]),
            hook_config_paths: list(&[".agents/hooks.json", "~/.gemini/config/hooks.json"]),
            transcript_locations: list(&["transcriptPath in hook payload"]),
            notes: text(
                "Observed v2.42.0. User/workspace hook failures fail open; org-required hooks fail \
                 closed. PreToolUse must exit 0 with valid JSON to deny; modification uses \
                 overwrite merge; context injection uses injectSteps. PreCompact is not \
                 documented (Unknown). Transcript access is Supported via transcriptPath in the \
                 hook payload. MCP supports stdio and streamable HTTP only, no legacy SSE.",
            ),
            docs: list(&[
                "https://antigravity.google/docs/hooks",
                "https://antigravity.google/docs/mcp",
            ]),
            checked_on: text(CHECKED_ON),
        },
        AdapterManifest {
            id: text("t3-code"),
            display_name: text("T3 Code"),
            verification: Verification::DocumentationVerified,
            runtime_tested: false,
            mechanisms: vec![Mechanism::Mcp],
            capabilities: all_unknown(),
            mcp: McpSupport {
                client: Support::Supported,
                transports: list(&["stdio", "http"]),
                config_hint: text("mcpServers in ~/.t3/userdata/settings.json"),
            },
            instruction_files: Vec::new(),
            hook_config_paths: Vec::new(),
            transcript_locations: Vec::new(),
            notes: text(
                "T3 is not a harness itself and no T3-native tool-call hook API was found. It is \
                 an MCP host that injects configured servers into provider sessions, so only MCP \
                 is claimed and all event capabilities remain Unknown. Documentation-verified \
                 only.",
            ),
            docs: list(&["https://t3.codes/docs/tools", "https://t3.codes/docs"]),
            checked_on: text(CHECKED_ON),
        },
        AdapterManifest {
            id: text("aider"),
            display_name: text("Aider"),
            verification: Verification::DocumentationVerified,
            runtime_tested: false,
            mechanisms: vec![Mechanism::Instructions],
            capabilities: all_unsupported(),
            mcp: McpSupport {
                client: Support::Unsupported,
                transports: Vec::new(),
                config_hint: String::new(),
            },
            instruction_files: list(&["CONVENTIONS.md"]),
            hook_config_paths: Vec::new(),
            transcript_locations: Vec::new(),
            notes: text(
                "Documentation-verified absence of native hooks, plugins and MCP. Lint/test are \
                 post-edit feedback loops, not gates. PyPI last release is 0.86.2 (2026-02-12). \
                 Instructions are supplied via `read: [CONVENTIONS.md]` in `.aider.conf.yml`.",
            ),
            docs: list(&[
                "https://aider.chat/docs/config/aider_conf.html",
                "https://aider.chat/docs/usage/lint-test.html",
            ]),
            checked_on: text(CHECKED_ON),
        },
    ]
}

/// Registry of harness adapter manifests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterRegistry {
    pub adapters: Vec<AdapterManifest>,
}

impl Default for AdapterRegistry {
    fn default() -> Self {
        Self::builtin()
    }
}

impl AdapterRegistry {
    /// Empty registry.
    pub fn new() -> Self {
        Self {
            adapters: Vec::new(),
        }
    }

    /// Registry pre-populated with [`builtin_adapters`].
    pub fn builtin() -> Self {
        Self {
            adapters: builtin_adapters(),
        }
    }

    /// Insert a manifest. A manifest with the same `id` is replaced in place.
    pub fn register(&mut self, manifest: AdapterManifest) {
        if let Some(existing) = self.adapters.iter_mut().find(|item| item.id == manifest.id) {
            *existing = manifest;
        } else {
            self.adapters.push(manifest);
        }
    }

    /// Look up a manifest by adapter id.
    pub fn get(&self, id: &str) -> Option<&AdapterManifest> {
        self.adapters.iter().find(|item| item.id == id)
    }

    /// All registered manifests in registration order.
    pub fn list(&self) -> &[AdapterManifest] {
        &self.adapters
    }

    /// Registered adapter ids in registration order.
    pub fn ids(&self) -> Vec<String> {
        self.adapters.iter().map(|item| item.id.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn enum_names_round_trip_through_serde() {
        for support in [
            Support::Supported,
            Support::Partial,
            Support::Unsupported,
            Support::Unknown,
        ] {
            let encoded = serde_json::to_string(&support).unwrap();
            assert_eq!(encoded, format!("\"{}\"", support.as_str()));
            assert_eq!(support.to_string(), support.as_str());
            let decoded: Support = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, support);
        }
        for mechanism in [
            Mechanism::Hooks,
            Mechanism::Plugin,
            Mechanism::Mcp,
            Mechanism::Instructions,
            Mechanism::Transcript,
            Mechanism::HttpApi,
        ] {
            let encoded = serde_json::to_string(&mechanism).unwrap();
            assert_eq!(encoded, format!("\"{}\"", mechanism.as_str()));
            assert_eq!(mechanism.to_string(), mechanism.as_str());
            let decoded: Mechanism = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, mechanism);
        }
        assert_eq!(
            serde_json::to_string(&Mechanism::HttpApi).unwrap(),
            "\"http_api\""
        );
        for verification in [
            Verification::DocumentationVerified,
            Verification::Preview,
            Verification::NotVerified,
        ] {
            let encoded = serde_json::to_string(&verification).unwrap();
            assert_eq!(encoded, format!("\"{}\"", verification.as_str()));
            let decoded: Verification = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, verification);
        }
    }

    #[test]
    fn defaults_are_conservative() {
        let capabilities = Capabilities::default();
        assert_eq!(capabilities.observe_events, Support::Unknown);
        assert_eq!(capabilities.block_tool_calls, Support::Unknown);
        assert_eq!(capabilities.modify_tool_input, Support::Unknown);
        assert_eq!(capabilities.inject_context, Support::Unknown);
        assert_eq!(capabilities.pre_compact, Support::Unknown);
        assert_eq!(capabilities.transcript_access, Support::Unknown);

        let mcp = McpSupport::default();
        assert_eq!(mcp.client, Support::Unknown);
        assert!(mcp.transports.is_empty());
        assert!(mcp.config_hint.is_empty());
    }

    #[test]
    fn builtin_manifests_cover_expected_harnesses() {
        let adapters = builtin_adapters();
        let ids: HashSet<_> = adapters.iter().map(|adapter| adapter.id.as_str()).collect();
        let expected = [
            "claude-code",
            "claude-desktop",
            "codex",
            "gemini-cli",
            "opencode",
            "cursor",
            "windsurf",
            "copilot",
            "cline",
            "roo-code",
            "kilo-code",
            "antigravity",
            "t3-code",
            "aider",
        ];
        assert_eq!(adapters.len(), expected.len());
        for id in expected {
            assert!(ids.contains(id), "missing adapter `{id}`");
        }
    }

    #[test]
    fn ids_are_unique() {
        let adapters = builtin_adapters();
        let unique: HashSet<_> = adapters.iter().map(|adapter| adapter.id.as_str()).collect();
        assert_eq!(unique.len(), adapters.len());
    }

    #[test]
    fn every_adapter_is_documented_and_unclaimed_runtime() {
        for adapter in builtin_adapters() {
            assert!(!adapter.id.is_empty());
            assert!(!adapter.display_name.is_empty());
            assert!(!adapter.docs.is_empty(), "{} has no docs", adapter.id);
            assert!(
                adapter.docs.iter().all(|doc| doc.starts_with("https://")),
                "{} has a non-https doc",
                adapter.id
            );
            assert!(
                !adapter.notes.trim().is_empty(),
                "{} has no notes",
                adapter.id
            );
            assert_eq!(adapter.checked_on, "2026-12-18");
            assert!(
                !adapter.runtime_tested,
                "{} claims runtime tests",
                adapter.id
            );
            assert!(!adapter.mechanisms.is_empty());
        }
    }

    #[test]
    fn claude_code_can_block_and_inject() {
        let registry = AdapterRegistry::builtin();
        let manifest = registry.get("claude-code").expect("claude-code manifest");
        assert_eq!(manifest.verification, Verification::DocumentationVerified);
        assert_eq!(manifest.capabilities.block_tool_calls, Support::Supported);
        assert_eq!(manifest.capabilities.observe_events, Support::Supported);
        assert_eq!(manifest.capabilities.modify_tool_input, Support::Supported);
        assert_eq!(manifest.capabilities.inject_context, Support::Supported);
        assert_eq!(manifest.capabilities.pre_compact, Support::Supported);
        assert_eq!(manifest.capabilities.transcript_access, Support::Supported);
        assert_eq!(manifest.mcp.client, Support::Supported);
    }

    #[test]
    fn codex_and_claude_code_require_conservative_notes() {
        let registry = AdapterRegistry::builtin();
        let codex = registry.get("codex").unwrap();
        assert_eq!(codex.capabilities.block_tool_calls, Support::Supported);
        assert!(codex.notes.contains("trusted"));
        assert!(codex.notes.contains("guardrail"));

        let claude_desktop = registry.get("claude-desktop").unwrap();
        assert_eq!(
            claude_desktop.capabilities.block_tool_calls,
            Support::Partial
        );
        assert!(claude_desktop.notes.contains("NOT VERIFIED"));
    }

    #[test]
    fn unsupported_harnesses_report_no_hooks() {
        let registry = AdapterRegistry::builtin();

        let roo = registry.get("roo-code").unwrap();
        assert!(!roo.mechanisms.contains(&Mechanism::Hooks));
        assert_eq!(
            roo.mechanisms,
            vec![Mechanism::Mcp, Mechanism::Instructions]
        );
        assert_eq!(roo.capabilities.observe_events, Support::Unknown);
        assert_eq!(roo.capabilities.block_tool_calls, Support::Unsupported);
        assert_eq!(roo.capabilities.modify_tool_input, Support::Unsupported);
        assert_eq!(roo.capabilities.inject_context, Support::Unsupported);
        assert_eq!(roo.capabilities.pre_compact, Support::Unsupported);
        assert_eq!(roo.capabilities.transcript_access, Support::Unsupported);

        let aider = registry.get("aider").unwrap();
        assert!(!aider.mechanisms.contains(&Mechanism::Hooks));
        assert_eq!(aider.mechanisms, vec![Mechanism::Instructions]);
        assert_eq!(aider.capabilities, all_unsupported());
        assert_eq!(aider.mcp.client, Support::Unsupported);

        let t3 = registry.get("t3-code").unwrap();
        assert!(!t3.mechanisms.contains(&Mechanism::Hooks));
        assert_eq!(t3.mechanisms, vec![Mechanism::Mcp]);
        assert_eq!(t3.capabilities, all_unknown());
    }

    #[test]
    fn special_capability_caveats_are_preserved() {
        let registry = AdapterRegistry::builtin();

        let cursor = registry.get("cursor").unwrap();
        assert_eq!(cursor.capabilities.pre_compact, Support::Unsupported);

        let opencode = registry.get("opencode").unwrap();
        assert_eq!(opencode.capabilities.transcript_access, Support::Partial);

        let copilot = registry.get("copilot").unwrap();
        assert_eq!(copilot.verification, Verification::Preview);
        assert_eq!(copilot.capabilities.block_tool_calls, Support::Partial);

        let antigravity = registry.get("antigravity").unwrap();
        assert_eq!(antigravity.capabilities.pre_compact, Support::Unknown);
        assert_eq!(
            antigravity.capabilities.transcript_access,
            Support::Supported
        );
    }

    #[test]
    fn manifests_round_trip_through_json() {
        let adapters = builtin_adapters();
        let json = serde_json::to_string(&adapters).unwrap();
        let decoded: Vec<AdapterManifest> = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, adapters);
    }

    #[test]
    fn registry_builtin_get_list_ids_and_register() {
        let registry = AdapterRegistry::builtin();
        assert_eq!(registry, AdapterRegistry::default());
        assert_eq!(registry.list().len(), 14);
        assert_eq!(registry.ids().len(), 14);
        assert!(registry.get("claude-code").is_some());
        assert!(registry.get("does-not-exist").is_none());

        let mut custom = AdapterRegistry::new();
        assert!(custom.list().is_empty());
        let mut manifest = builtin_adapters().remove(0);
        manifest.notes = "first".into();
        custom.register(manifest.clone());
        assert_eq!(custom.get("claude-code").unwrap().notes, "first");

        manifest.notes = "replaced".into();
        custom.register(manifest);
        assert_eq!(custom.list().len(), 1);
        assert_eq!(custom.get("claude-code").unwrap().notes, "replaced");
        assert_eq!(custom.ids(), vec!["claude-code".to_string()]);
    }

    #[test]
    fn registry_round_trips_through_json() {
        let registry = AdapterRegistry::builtin();
        let json = serde_json::to_string_pretty(&registry).unwrap();
        let decoded: AdapterRegistry = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, registry);
    }
}
