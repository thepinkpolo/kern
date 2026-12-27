//! Deterministic policy engine for Kern.
//!
//! The engine evaluates an [`Action`] (a file write, a shell command, a
//! dependency addition, a deploy or a network call) against a
//! [`PolicySection`] loaded from the trusted project configuration and returns
//! a [`PolicyDecision`].
//!
//! # Guarantees and limits
//!
//! * Evaluation is pure and deterministic: it reads only the compiled policy
//!   and the action. It never executes commands, touches the filesystem or
//!   trusts action metadata.
//! * Precedence is fixed: any `deny` wins, then any `require_approval`, then
//!   `allow`; rules with the `audit` effect never change the outcome and only
//!   set [`PolicyDecision::audit_only`] when nothing else matched.
//! * Policies are **advisory** unless a blocking-capable adapter enforces the
//!   decision. Kern can always tell the developer what it decided, but an
//!   adapter that does not consult the engine is outside its control.

use std::fmt;
use std::str::FromStr;

use globset::{GlobBuilder, GlobMatcher};
use serde::{Deserialize, Serialize};

use kern_core::action::{normalize_rel_path, parse_action_kind, ActionKind};
use kern_core::config::{PolicyRule, PolicySection};
use kern_core::error::{KernError, Result};

mod shell_paths;

pub use shell_paths::extract_shell_write_paths;

/// Wildcard rule-id labels for the built-in pattern lists.
pub const RULE_PROTECTED_PATHS: &str = "protected_paths";
pub const RULE_RESTRICTED_COMMANDS: &str = "restricted_commands";
pub const RULE_APPROVAL_COMMANDS: &str = "approval_commands";
pub const RULE_RESTRICTED_DEPENDENCIES: &str = "restricted_dependencies";

/// An operation an agent is about to perform.
#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    pub kind: ActionKind,
    /// Path, command line, dependency name, deploy target or host, depending
    /// on `kind`.
    pub target: String,
    /// Session that requested the action, when known.
    pub session_id: Option<String>,
    /// Opaque caller metadata. Never interpreted by the engine.
    pub metadata: serde_json::Value,
}

impl Action {
    pub fn new(kind: ActionKind, target: impl Into<String>) -> Self {
        Self {
            kind,
            target: target.into(),
            session_id: None,
            metadata: serde_json::Value::Null,
        }
    }

    pub fn with_session(mut self, id: impl Into<String>) -> Self {
        self.session_id = Some(id.into());
        self
    }

    pub fn with_metadata(mut self, value: serde_json::Value) -> Self {
        self.metadata = value;
        self
    }
}

/// Final effect of evaluating a policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Allow,
    RequireApproval,
    Deny,
}

impl Effect {
    pub fn as_str(self) -> &'static str {
        match self {
            Effect::Allow => "allow",
            Effect::RequireApproval => "require_approval",
            Effect::Deny => "deny",
        }
    }

    /// Only a plain `allow` permits execution without further steps.
    pub fn permits_execution(self) -> bool {
        matches!(self, Effect::Allow)
    }
}

impl fmt::Display for Effect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Effect configured on an individual rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleEffect {
    Allow,
    Deny,
    RequireApproval,
    Audit,
}

impl RuleEffect {
    pub fn as_str(self) -> &'static str {
        match self {
            RuleEffect::Allow => "allow",
            RuleEffect::Deny => "deny",
            RuleEffect::RequireApproval => "require_approval",
            RuleEffect::Audit => "audit",
        }
    }
}

impl fmt::Display for RuleEffect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for RuleEffect {
    type Err = KernError;

    fn from_str(value: &str) -> Result<Self> {
        let normalized = value.trim().to_ascii_lowercase().replace(['-', ' '], "_");
        match normalized.as_str() {
            "allow" => Ok(RuleEffect::Allow),
            "deny" => Ok(RuleEffect::Deny),
            "require_approval" | "approval" | "requireapproval" => Ok(RuleEffect::RequireApproval),
            "audit" => Ok(RuleEffect::Audit),
            other => Err(KernError::InvalidInput(format!(
                "unknown policy rule effect `{other}`"
            ))),
        }
    }
}

/// A rule that contributed to a decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchedRule {
    pub rule_id: String,
    pub description: String,
    pub effect: RuleEffect,
    /// The glob pattern that matched, or `*` for catch-all explicit rules.
    pub detail: String,
}

/// Result of evaluating one action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PolicyDecision {
    pub action_kind: ActionKind,
    pub target: String,
    pub effect: Effect,
    pub permits_execution: bool,
    pub matched_rules: Vec<MatchedRule>,
    pub reason: String,
    /// True only when the match set consisted solely of `audit` rules.
    pub audit_only: bool,
}

/// Human-readable description of one configured rule, used by
/// `kern policies list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyRuleSummary {
    pub rule_id: String,
    pub description: String,
    pub effect: RuleEffect,
    /// `builtin` for the policy lists, `config` for explicit `[[policy.rules]]`.
    pub source: String,
}

/// Paths use strict glob semantics (`*` does not cross `/`), while command and
/// dependency patterns use loose semantics (`*` matches any characters,
/// including `/`), because commands and package names are not file paths.
#[derive(Debug, Clone)]
struct Pattern {
    raw: String,
    strict: Vec<GlobMatcher>,
    loose: Vec<GlobMatcher>,
}

impl Pattern {
    fn compile(raw: &str) -> Result<Self> {
        let mut strict = vec![build_matcher(raw, true)?];
        // `**/.env` should also match a root-level `.env`.
        if let Some(stripped) = raw.strip_prefix("**/") {
            if !stripped.is_empty() {
                strict.push(build_matcher(stripped, true)?);
            }
        }
        let loose = vec![build_matcher(raw, false)?];
        Ok(Self {
            raw: raw.to_string(),
            strict,
            loose,
        })
    }

    fn is_match_path(&self, value: &str) -> bool {
        self.strict.iter().any(|matcher| matcher.is_match(value))
    }

    fn is_match_text(&self, value: &str) -> bool {
        self.loose.iter().any(|matcher| matcher.is_match(value))
    }

    fn is_match_command(&self, value: &str) -> bool {
        let pattern_tokens: Vec<&str> = self.raw.split_whitespace().collect();
        // A command pattern containing an absolute-path token (for example
        // `rm -rf /*`) must interpret that token as a path glob, where `*`
        // does not cross `/`. Otherwise `rm -rf /*` would match every
        // absolute path such as `/tmp/build`.
        if pattern_tokens
            .iter()
            .skip(1)
            .any(|token| token.starts_with('/'))
        {
            let value_tokens: Vec<&str> = value.split_whitespace().collect();
            if pattern_tokens.len() != value_tokens.len() {
                return false;
            }
            return pattern_tokens.iter().zip(value_tokens.iter()).all(
                |(pattern_token, value_token)| {
                    if pattern_token.starts_with('/') {
                        shell_glob_matches(pattern_token, value_token)
                    } else {
                        build_matcher(pattern_token, false)
                            .map(|matcher| matcher.is_match(value_token))
                            .unwrap_or(false)
                    }
                },
            );
        }
        self.is_match_text(value)
    }
}

fn shell_glob_matches(pattern: &str, path: &str) -> bool {
    let pattern_absolute = pattern.starts_with('/');
    let path_absolute = path.starts_with('/');
    if pattern_absolute != path_absolute {
        return false;
    }
    let pattern_parts: Vec<&str> = pattern.split('/').filter(|part| !part.is_empty()).collect();
    let path_parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    match_path_components(&pattern_parts, &path_parts)
}

fn match_path_components(pattern: &[&str], path: &[&str]) -> bool {
    let Some((first_pattern, rest_pattern)) = pattern.split_first() else {
        return path.is_empty();
    };
    if *first_pattern == "**" {
        if match_path_components(rest_pattern, path) {
            return true;
        }
        if let Some((first_path, rest_path)) = path.split_first() {
            if !first_path.starts_with('.') && match_path_components(pattern, rest_path) {
                return true;
            }
        }
        return false;
    }
    let Some((first_path, rest_path)) = path.split_first() else {
        return false;
    };
    component_glob_matches(first_pattern, first_path)
        && match_path_components(rest_pattern, rest_path)
}

fn component_glob_matches(pattern: &str, text: &str) -> bool {
    if text.starts_with('.') && !pattern.starts_with('.') {
        return false;
    }
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let mut memo = vec![vec![None; text.len() + 1]; pattern.len() + 1];
    component_glob_rec(&pattern, &text, 0, 0, &mut memo)
}

fn component_glob_rec(
    pattern: &[char],
    text: &[char],
    pattern_index: usize,
    text_index: usize,
    memo: &mut [Vec<Option<bool>>],
) -> bool {
    if let Some(result) = memo[pattern_index][text_index] {
        return result;
    }
    let result = if pattern_index == pattern.len() {
        text_index == text.len()
    } else {
        match pattern[pattern_index] {
            '*' => {
                component_glob_rec(pattern, text, pattern_index + 1, text_index, memo)
                    || (text_index < text.len()
                        && component_glob_rec(pattern, text, pattern_index, text_index + 1, memo))
            }
            '?' => {
                text_index < text.len()
                    && component_glob_rec(pattern, text, pattern_index + 1, text_index + 1, memo)
            }
            '[' => {
                if let Some(close_offset) = pattern[pattern_index + 1..]
                    .iter()
                    .position(|ch| *ch == ']')
                {
                    let close = pattern_index + 1 + close_offset;
                    let class = &pattern[pattern_index + 1..close];
                    let matches =
                        text_index < text.len() && char_class_matches(class, text[text_index]);
                    matches && component_glob_rec(pattern, text, close + 1, text_index + 1, memo)
                } else {
                    text_index < text.len()
                        && text[text_index] == '['
                        && component_glob_rec(
                            pattern,
                            text,
                            pattern_index + 1,
                            text_index + 1,
                            memo,
                        )
                }
            }
            literal => {
                text_index < text.len()
                    && text[text_index] == literal
                    && component_glob_rec(pattern, text, pattern_index + 1, text_index + 1, memo)
            }
        }
    };
    memo[pattern_index][text_index] = Some(result);
    result
}

fn char_class_matches(class: &[char], ch: char) -> bool {
    if let Some((first, rest)) = class.split_first() {
        let negated = *first == '!' || *first == '^';
        let mut matched = false;
        let mut index = 0usize;
        while index < rest.len() {
            if index + 2 < rest.len() && rest[index + 1] == '-' {
                if rest[index] <= ch && ch <= rest[index + 2] {
                    matched = true;
                }
                index += 3;
            } else {
                if rest[index] == ch {
                    matched = true;
                }
                index += 1;
            }
        }
        if negated {
            !matched
        } else {
            matched
        }
    } else {
        false
    }
}

fn path_has_glob(path: &str) -> bool {
    path.contains(['*', '?', '['])
}

fn witness_from_glob(pattern: &str) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::new();
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '*' => {
                while index < chars.len() && chars[index] == '*' {
                    index += 1;
                }
                out.push('x');
            }
            '?' => {
                out.push('x');
                index += 1;
            }
            '[' => {
                if let Some(close_offset) = chars[index + 1..].iter().position(|ch| *ch == ']') {
                    index = index + close_offset + 2;
                    out.push('x');
                } else {
                    out.push('[');
                    index += 1;
                }
            }
            ch => {
                out.push(ch);
                index += 1;
            }
        }
    }
    out
}

fn push_witness(out: &mut Vec<String>, witness: &str) {
    let trimmed = witness.trim_end_matches('/');
    if !trimmed.is_empty() && !out.iter().any(|existing| existing == trimmed) {
        out.push(trimmed.to_string());
    }
}

fn protected_witnesses(pattern: &str) -> Vec<String> {
    let mut bases: Vec<String> = Vec::new();
    if let Some(rest) = pattern.strip_prefix("**/") {
        bases.push(rest.to_string());
        bases.push(format!("sub/{rest}"));
    } else {
        bases.push(pattern.to_string());
    }
    let mut out: Vec<String> = Vec::new();
    for base in bases {
        if let Some(prefix) = base.strip_suffix("/**") {
            let directory = witness_from_glob(prefix);
            push_witness(&mut out, &directory);
        }
        let witness = witness_from_glob(&base);
        push_witness(&mut out, &witness);
    }
    out
}

fn glob_target_may_match_protected(pattern: &Pattern, path: &str) -> bool {
    // A bare `*` is intentionally allowed outside the root: it does not name
    // any protected file specifically, unlike `.env*`.
    if path == "*" {
        return false;
    }
    let witnesses = protected_witnesses(&pattern.raw);
    if witnesses
        .iter()
        .any(|witness| shell_glob_matches(path, witness))
    {
        return true;
    }
    if let Some(rest) = pattern.raw.strip_prefix("**/") {
        let rest_witnesses = protected_witnesses(rest);
        let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        for start in 0..parts.len() {
            let suffix = parts[start..].join("/");
            if rest_witnesses
                .iter()
                .any(|witness| shell_glob_matches(&suffix, witness))
            {
                return true;
            }
        }
    }
    false
}

fn build_matcher(pattern: &str, literal_separator: bool) -> Result<GlobMatcher> {
    GlobBuilder::new(pattern)
        .literal_separator(literal_separator)
        .backslash_escape(false)
        .build()
        .map(|glob| glob.compile_matcher())
        .map_err(|err| KernError::Config(format!("invalid policy glob `{pattern}`: {err}")))
}

fn compile_patterns(patterns: &[String], field: &str) -> Result<Vec<Pattern>> {
    patterns
        .iter()
        .map(|pattern| {
            Pattern::compile(pattern).map_err(|err| match err {
                KernError::Config(message) => {
                    KernError::Config(format!("policy.{field}: {message}"))
                }
                other => other,
            })
        })
        .collect()
}

#[derive(Debug, Clone)]
struct CompiledRule {
    id: String,
    description: String,
    /// `None` means the rule applies to every action kind.
    action: Option<ActionKind>,
    effect: RuleEffect,
    /// `None` means the rule applies to every target.
    target: Option<Pattern>,
    target_detail: String,
}

/// Compiled, immutable policy ready for repeated evaluation.
#[derive(Debug, Clone)]
pub struct PolicyEngine {
    protected_paths: Vec<Pattern>,
    restricted_commands: Vec<Pattern>,
    approval_commands: Vec<Pattern>,
    restricted_dependencies: Vec<Pattern>,
    explicit: Vec<CompiledRule>,
}

impl PolicyEngine {
    /// Compile a policy section. Invalid globs, effects, actions or targets are
    /// rejected with [`KernError::Config`].
    pub fn new(section: &PolicySection) -> Result<Self> {
        let protected_paths = compile_patterns(&section.protected_paths, RULE_PROTECTED_PATHS)?;
        let restricted_commands =
            compile_patterns(&section.restricted_commands, RULE_RESTRICTED_COMMANDS)?;
        let approval_commands =
            compile_patterns(&section.approval_commands, RULE_APPROVAL_COMMANDS)?;
        let restricted_dependencies = compile_patterns(
            &section.restricted_dependencies,
            RULE_RESTRICTED_DEPENDENCIES,
        )?;

        let mut explicit = Vec::with_capacity(section.rules.len());
        for rule in &section.rules {
            explicit.push(compile_rule(rule)?);
        }

        Ok(Self {
            protected_paths,
            restricted_commands,
            approval_commands,
            restricted_dependencies,
            explicit,
        })
    }

    /// Number of active patterns and explicit rules.
    pub fn rule_count(&self) -> usize {
        self.protected_paths.len()
            + self.restricted_commands.len()
            + self.approval_commands.len()
            + self.restricted_dependencies.len()
            + self.explicit.len()
    }

    /// List built-in pattern rules followed by explicit rules in config order.
    pub fn summary(&self) -> Vec<PolicyRuleSummary> {
        let mut out = Vec::with_capacity(self.rule_count());
        let mut push_list =
            |rule_id: &str, effect: RuleEffect, label: &str, patterns: &[Pattern]| {
                for pattern in patterns {
                    out.push(PolicyRuleSummary {
                        rule_id: rule_id.to_string(),
                        description: format!("{label} `{}`", pattern.raw),
                        effect,
                        source: "builtin".to_string(),
                    });
                }
            };
        push_list(
            RULE_PROTECTED_PATHS,
            RuleEffect::Deny,
            "Protected path pattern",
            &self.protected_paths,
        );
        push_list(
            RULE_RESTRICTED_COMMANDS,
            RuleEffect::Deny,
            "Restricted command pattern",
            &self.restricted_commands,
        );
        push_list(
            RULE_APPROVAL_COMMANDS,
            RuleEffect::RequireApproval,
            "Approval command pattern",
            &self.approval_commands,
        );
        push_list(
            RULE_RESTRICTED_DEPENDENCIES,
            RuleEffect::Deny,
            "Restricted dependency pattern",
            &self.restricted_dependencies,
        );
        for rule in &self.explicit {
            out.push(PolicyRuleSummary {
                rule_id: rule.id.clone(),
                description: rule.description.clone(),
                effect: rule.effect,
                source: "config".to_string(),
            });
        }
        out
    }

    /// Evaluate one action against the compiled policy.
    pub fn evaluate(&self, action: &Action) -> PolicyDecision {
        let targets = target_variants(action.kind, &action.target);
        let path_semantics = matches!(action.kind, ActionKind::FileWrite | ActionKind::FileDelete);
        let mut matched: Vec<MatchedRule> = Vec::new();

        match action.kind {
            ActionKind::FileWrite | ActionKind::FileDelete => {
                for pattern in &self.protected_paths {
                    if targets.variants.iter().any(|path| protects(pattern, path)) {
                        matched.push(MatchedRule {
                            rule_id: RULE_PROTECTED_PATHS.to_string(),
                            description: "Path is protected against writes and deletes".to_string(),
                            effect: RuleEffect::Deny,
                            detail: pattern.raw.clone(),
                        });
                    }
                }
            }
            ActionKind::Command => {
                let written_paths =
                    shell_paths::extract_shell_write_path_candidates(&action.target);
                for pattern in &self.protected_paths {
                    if written_paths.iter().any(|path| protects(pattern, path)) {
                        matched.push(MatchedRule {
                            rule_id: RULE_PROTECTED_PATHS.to_string(),
                            description: "Path is protected against writes and deletes".to_string(),
                            effect: RuleEffect::Deny,
                            detail: pattern.raw.clone(),
                        });
                    }
                }
                for pattern in &self.restricted_commands {
                    if matches_any_command(pattern, &targets.variants) {
                        matched.push(MatchedRule {
                            rule_id: RULE_RESTRICTED_COMMANDS.to_string(),
                            description: "Command is restricted".to_string(),
                            effect: RuleEffect::Deny,
                            detail: pattern.raw.clone(),
                        });
                    }
                }
                for pattern in &self.approval_commands {
                    if matches_any_command(pattern, &targets.variants) {
                        matched.push(MatchedRule {
                            rule_id: RULE_APPROVAL_COMMANDS.to_string(),
                            description: "Command requires explicit approval".to_string(),
                            effect: RuleEffect::RequireApproval,
                            detail: pattern.raw.clone(),
                        });
                    }
                }
            }
            ActionKind::DependencyAdd => {
                for pattern in &self.restricted_dependencies {
                    if matches_any(pattern, &targets.variants, false) {
                        matched.push(MatchedRule {
                            rule_id: RULE_RESTRICTED_DEPENDENCIES.to_string(),
                            description: "Dependency is restricted".to_string(),
                            effect: RuleEffect::Deny,
                            detail: pattern.raw.clone(),
                        });
                    }
                }
            }
            ActionKind::Deploy | ActionKind::Network => {}
        }

        for rule in &self.explicit {
            if let Some(kind) = rule.action {
                if kind != action.kind {
                    continue;
                }
            }
            let target_matches = match &rule.target {
                None => true,
                Some(pattern) => matches_any(pattern, &targets.variants, path_semantics),
            };
            if !target_matches {
                continue;
            }
            matched.push(MatchedRule {
                rule_id: rule.id.clone(),
                description: rule.description.clone(),
                effect: rule.effect,
                detail: rule.target_detail.clone(),
            });
        }

        let deny_rules = rules_with_effect(&matched, RuleEffect::Deny);
        let approval_rules = rules_with_effect(&matched, RuleEffect::RequireApproval);
        let allow_rules = rules_with_effect(&matched, RuleEffect::Allow);
        let audit_rules = rules_with_effect(&matched, RuleEffect::Audit);

        let (effect, reason, audit_only) = if !deny_rules.is_empty() {
            (
                Effect::Deny,
                format!("denied by {}", describe_rules(&deny_rules)),
                false,
            )
        } else if !approval_rules.is_empty() {
            (
                Effect::RequireApproval,
                format!("approval required by {}", describe_rules(&approval_rules)),
                false,
            )
        } else if !allow_rules.is_empty() {
            (
                Effect::Allow,
                format!("allowed by {}", describe_rules(&allow_rules)),
                false,
            )
        } else if !audit_rules.is_empty() {
            (
                Effect::Allow,
                format!("audit only: {}", describe_rules(&audit_rules)),
                true,
            )
        } else {
            (Effect::Allow, "no policy rule matched".to_string(), false)
        };

        PolicyDecision {
            action_kind: action.kind,
            target: targets.display,
            effect,
            permits_execution: effect.permits_execution(),
            matched_rules: matched,
            reason,
            audit_only,
        }
    }
}

fn compile_rule(rule: &PolicyRule) -> Result<CompiledRule> {
    if rule.id.trim().is_empty() {
        return Err(KernError::Config("policy rule id must not be empty".into()));
    }
    let effect = rule.effect.parse::<RuleEffect>().map_err(|_| {
        KernError::Config(format!(
            "policy rule `{}` has invalid effect `{}`",
            rule.id, rule.effect
        ))
    })?;
    let action = parse_action_kind(&rule.action).map_err(|err| {
        KernError::Config(format!(
            "policy rule `{}` has invalid action `{}`: {err}",
            rule.id, rule.action
        ))
    })?;
    let trimmed_target = rule.target.trim();
    let (target, target_detail) = if trimmed_target.is_empty() || trimmed_target == "*" {
        (None, "*".to_string())
    } else {
        let pattern = Pattern::compile(trimmed_target).map_err(|err| match err {
            KernError::Config(message) => KernError::Config(format!(
                "policy rule `{}` has invalid target `{}`: {message}",
                rule.id, rule.target
            )),
            other => other,
        })?;
        (Some(pattern), trimmed_target.to_string())
    };
    Ok(CompiledRule {
        id: rule.id.clone(),
        description: rule.description.clone(),
        action,
        effect,
        target,
        target_detail,
    })
}

/// Whether `pattern` protects `path`. A `dir/**` pattern also protects `dir`
/// itself, because deleting or moving the directory takes its contents along.
fn protects(pattern: &Pattern, path: &str) -> bool {
    if is_exempt_protected_path(pattern, path) {
        return false;
    }
    if path_has_glob(path) {
        return glob_target_may_match_protected(pattern, path);
    }
    pattern.is_match_path(path)
        || (pattern.raw.ends_with("/**")
            && pattern.is_match_path(&format!("{}/_", path.trim_end_matches('/'))))
}

/// Safe files that the broad default wildcard patterns mention but should not
/// lock down: documented env templates and git's transient index lock file.
fn is_exempt_protected_path(pattern: &Pattern, path: &str) -> bool {
    let normalized = path.trim_end_matches('/');
    let file_name = normalized.rsplit('/').next().unwrap_or(normalized);
    if matches!(pattern.raw.as_str(), ".env.*" | "**/.env.*")
        && matches!(
            file_name,
            ".env.example" | ".env.template" | ".env.dist" | ".env.sample"
        )
    {
        return true;
    }
    if matches!(pattern.raw.as_str(), ".git/**" | "**/.git/**")
        && (normalized == ".git/index.lock" || normalized.ends_with("/.git/index.lock"))
    {
        return true;
    }
    false
}

fn matches_any(pattern: &Pattern, variants: &[String], path_semantics: bool) -> bool {
    variants.iter().any(|variant| {
        if path_semantics {
            pattern.is_match_path(variant)
        } else {
            pattern.is_match_text(variant)
        }
    })
}

fn matches_any_command(pattern: &Pattern, variants: &[String]) -> bool {
    variants
        .iter()
        .any(|variant| pattern.is_match_command(variant))
}

fn rules_with_effect(matched: &[MatchedRule], effect: RuleEffect) -> Vec<&MatchedRule> {
    matched
        .iter()
        .filter(|rule| rule.effect == effect)
        .collect()
}

fn describe_rules(rules: &[&MatchedRule]) -> String {
    rules
        .iter()
        .map(|rule| {
            if rule.detail.is_empty() || rule.detail == "*" {
                rule.rule_id.clone()
            } else {
                format!("{} ({})", rule.rule_id, rule.detail)
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

struct TargetVariants {
    display: String,
    variants: Vec<String>,
}

fn push_unique(variants: &mut Vec<String>, value: &str) {
    if !value.is_empty() && !variants.iter().any(|existing| existing == value) {
        variants.push(value.to_string());
    }
}

fn target_variants(kind: ActionKind, target: &str) -> TargetVariants {
    let mut variants: Vec<String> = Vec::new();
    let display = match kind {
        ActionKind::FileWrite | ActionKind::FileDelete => {
            let normalized = normalize_rel_path(target);
            push_unique(&mut variants, &normalized);
            normalized
        }
        ActionKind::Command => {
            let full = collapse_whitespace(target);
            push_unique(&mut variants, &full);
            collect_command_variants(target, 0, &mut variants);
            full
        }
        ActionKind::DependencyAdd => {
            let normalized = target.trim().to_ascii_lowercase();
            push_unique(&mut variants, &normalized);
            normalized
        }
        ActionKind::Deploy | ActionKind::Network => {
            let normalized = target.trim().to_string();
            push_unique(&mut variants, &normalized);
            normalized
        }
    };
    TargetVariants { display, variants }
}

/// Collapse every whitespace run to a single space and trim the ends.
fn collapse_whitespace(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

const MAX_COMMAND_DEPTH: usize = 3;

fn executable_basename(token: &str) -> String {
    let normalized = token.replace('\\', "/");
    let base = normalized.rsplit('/').next().unwrap_or(&normalized);
    let lower = base.to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
}

fn is_env_assignment(token: &str) -> bool {
    let Some((name, _)) = token.split_once('=') else {
        return false;
    };
    !name.is_empty()
        && name.chars().enumerate().all(|(index, ch)| {
            if index == 0 {
                ch.is_ascii_alphabetic() || ch == '_'
            } else {
                ch.is_ascii_alphanumeric() || ch == '_'
            }
        })
}

/// Collects normalized command variants used only for deterministic glob
/// matching; never executed. The goal is to defeat trivial evasions (wrappers,
/// absolute binary paths, quoting, shell `-c`, command substitutions and
/// `git` global options) without pretending to be a full shell parser.
fn collect_command_variants(raw: &str, depth: usize, out: &mut Vec<String>) {
    if depth > MAX_COMMAND_DEPTH {
        return;
    }
    let cleaned_raw = strip_shell_comments(raw);
    let collapsed = collapse_whitespace(&cleaned_raw);
    if collapsed.is_empty() {
        return;
    }
    push_unique(out, &collapsed);

    for inner in extract_nested_commands(&cleaned_raw) {
        collect_command_variants(&inner, depth + 1, out);
    }

    for segment in split_shell_segments(&cleaned_raw) {
        push_unique(out, &segment);
        let tokens = sanitize_shell_tokens(shell_tokens(&segment));
        if tokens.is_empty() {
            continue;
        }
        let mut current = tokens.clone();
        loop {
            push_unique(out, &current.join(" "));
            push_command_shape_variants(&current, out);
            if let Some(inner) = shell_wrapped_inner(&current) {
                collect_command_variants(&inner, depth + 1, out);
            }
            let next = strip_one_wrapper(&current);
            match next {
                Some(next) if next != current => current = sanitize_shell_tokens(next),
                _ => break,
            }
        }
    }
}

/// Strip shell comments (`#` at the start of a word, outside quotes) while
/// preserving newlines so later line-oriented processing still works.
pub(crate) fn strip_shell_comments(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len());
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut previous: Option<char> = None;
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            out.push(ch);
            previous = Some(ch);
            escaped = false;
            index += 1;
            continue;
        }
        if quote == Some('\'') {
            out.push(ch);
            previous = Some(ch);
            if ch == '\'' {
                quote = None;
            }
            index += 1;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            out.push(ch);
            previous = Some(ch);
            escaped = true;
            index += 1;
            continue;
        }
        if let Some(active) = quote {
            out.push(ch);
            previous = Some(ch);
            if ch == active {
                quote = None;
            }
            index += 1;
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            out.push(ch);
            previous = Some(ch);
            index += 1;
            continue;
        }
        let at_word_start = match previous {
            None => true,
            Some(prev) => {
                prev.is_whitespace()
                    || matches!(prev, ';' | '&' | '|' | '(' | ')' | '{' | '}' | '<' | '>')
            }
        };
        if ch == '#' && at_word_start {
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
            continue;
        }
        out.push(ch);
        previous = Some(ch);
        index += 1;
    }
    out
}

const SHELL_PREFIX_WORDS: &[&str] = &[
    "if", "then", "elif", "else", "fi", "for", "while", "until", "do", "done", "case", "esac",
    "select", "time", "!", "{", "}", "(", ")", "function",
];

/// Normalize shell grouping/control-flow noise out of a token list so commands
/// like `(rm .env)`, `{ rm .env; }` and `if true; then rm .env; fi` are still
/// recognized by their leading executable.
pub(crate) fn sanitize_shell_tokens(mut tokens: Vec<String>) -> Vec<String> {
    for token in &mut tokens {
        if token == "{}" {
            continue;
        }
        while token.starts_with('(') || token.starts_with('{') {
            token.remove(0);
        }
        while token.ends_with(')') {
            token.pop();
        }
    }
    tokens.retain(|token| !token.is_empty() && token != "}" && token != ")");
    while tokens
        .first()
        .is_some_and(|first| SHELL_PREFIX_WORDS.contains(&first.as_str()))
    {
        tokens.remove(0);
    }
    tokens
}

/// Split a raw command line into quote-aware segments on `&&`, `||`, `;`,
/// `|`, background `&` and newlines. Separators inside quotes are preserved.
fn split_shell_segments(raw: &str) -> Vec<String> {
    split_shell_segments_tagged(raw)
        .into_iter()
        .map(|(_, segment)| segment)
        .collect()
}

pub(crate) fn split_shell_pipeline_groups(raw: &str) -> Vec<Vec<String>> {
    let mut groups: Vec<Vec<String>> = Vec::new();
    let mut group: Vec<String> = Vec::new();
    for (ends_with_pipe, segment) in split_shell_segments_tagged(raw) {
        group.push(segment);
        if !ends_with_pipe {
            groups.push(std::mem::take(&mut group));
        }
    }
    if !group.is_empty() {
        groups.push(group);
    }
    groups
}

/// Returns `(is_pipeline_separator, segment)` in source order.
fn split_shell_segments_tagged(raw: &str) -> Vec<(bool, String)> {
    let mut segments: Vec<(bool, String)> = Vec::new();
    let mut current = String::new();
    let mut chars = raw.chars().peekable();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    while let Some(ch) = chars.next() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if quote == Some('\'') {
            current.push(ch);
            if ch == '\'' {
                quote = None;
            }
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            current.push(ch);
            escaped = true;
            continue;
        }
        if let Some(active) = quote {
            current.push(ch);
            if ch == active {
                quote = None;
            }
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            current.push(ch);
            continue;
        }
        let mut separator = false;
        let mut is_pipe = false;
        match ch {
            '&' => {
                if chars.peek() == Some(&'&') {
                    chars.next();
                    separator = true;
                } else if chars.peek().is_some_and(|next| next.is_ascii_digit())
                    && current.trim_end().ends_with('>')
                {
                    // `2>&1` style redirection, not a command separator.
                    separator = false;
                } else {
                    separator = true;
                }
            }
            '|' => {
                if current.trim_end().ends_with('>') {
                    // `>|` is a clobbering redirection, not a pipeline.
                } else if chars.peek() == Some(&'|') {
                    chars.next();
                    separator = true;
                } else {
                    separator = true;
                    is_pipe = true;
                }
            }
            ';' | '\n' | '\r' => separator = true,
            _ => {}
        }
        if separator {
            let cleaned = collapse_whitespace(&current);
            if !cleaned.is_empty() {
                segments.push((is_pipe, cleaned));
            }
            current.clear();
        } else {
            current.push(ch);
        }
    }
    let cleaned = collapse_whitespace(&current);
    if !cleaned.is_empty() {
        segments.push((false, cleaned));
    }
    segments
}

/// Extract `$(...)` and backtick command substitutions as separate commands.
fn extract_nested_commands(raw: &str) -> Vec<String> {
    let chars: Vec<char> = raw.chars().collect();
    let mut inner = Vec::new();
    let mut index = 0usize;
    while index < chars.len() {
        if chars[index] == '$' && index + 1 < chars.len() && chars[index + 1] == '(' {
            let mut depth = 0usize;
            let mut quote: Option<char> = None;
            let mut end = None;
            let mut j = index + 1;
            while j < chars.len() {
                let c = chars[j];
                if let Some(q) = quote {
                    if c == q {
                        quote = None;
                    }
                } else if c == '\'' || c == '"' {
                    quote = Some(c);
                } else if c == '(' {
                    depth += 1;
                } else if c == ')' {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        end = Some(j);
                        break;
                    }
                }
                j += 1;
            }
            if let Some(end) = end {
                let content: String = chars[index + 2..end].iter().collect();
                if !content.trim().is_empty() {
                    inner.push(content);
                }
                index = end + 1;
                continue;
            }
        } else if chars[index] == '`' {
            if let Some(end) = chars[index + 1..].iter().position(|c| *c == '`') {
                let content: String = chars[index + 1..index + 1 + end].iter().collect();
                if !content.trim().is_empty() {
                    inner.push(content);
                }
                index = index + 1 + end + 1;
                continue;
            }
        }
        index += 1;
    }
    inner
}

/// Shell-like tokenization with quote and backslash handling. Operators have
/// already been split out by [`split_shell_segments`].
fn shell_tokens(segment: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut chars = segment.chars().peekable();
    while let Some(ch) = chars.next() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if quote == Some('\'') {
            if ch == '\'' {
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }
        if ch == '\\' {
            if chars.peek().is_some_and(|next| next.is_whitespace()) {
                current.push(ch);
                continue;
            }
            escaped = true;
            continue;
        }
        if let Some(active) = quote {
            if ch == active {
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            continue;
        }
        if ch.is_whitespace() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn git_subcommand_tokens(tokens: &[String]) -> Option<Vec<String>> {
    if tokens.first().map(|t| executable_basename(t)) != Some("git".to_string()) {
        return None;
    }
    let mut index = 1usize;
    while index < tokens.len() {
        let token = &tokens[index];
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
        if takes_value && index < tokens.len() {
            index += 1;
        }
    }
    if index >= tokens.len() {
        return None;
    }
    let mut normalized = vec!["git".to_string()];
    normalized.extend(tokens[index..].iter().cloned());
    Some(normalized)
}

fn rm_target_is_root_like(target: &str) -> bool {
    let trimmed = target.trim().trim_end_matches('*');
    let lower = trimmed.to_ascii_lowercase();
    if matches!(trimmed, "/" | "//" | "/." | "/.." | "." | "./" | "./.") {
        return true;
    }
    if lower.starts_with("~/") {
        return false;
    }
    let bytes = lower.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && {
        let rest = &lower[2..];
        rest.is_empty() || rest == "/" || rest == "\\"
    }
}

fn rm_target_is_home_like(target: &str) -> bool {
    let trimmed = target.trim().trim_end_matches('/');
    matches!(
        trimmed,
        "~" | "~/*" | "$HOME" | "${HOME}" | "$HOME/*" | "${HOME}/*"
    )
}

fn canonical_rm_variant(tokens: &[String]) -> Option<String> {
    if tokens.first().map(|t| executable_basename(t)) != Some("rm".to_string()) {
        return None;
    }
    let mut recursive = false;
    let mut force = false;
    let mut targets: Vec<&str> = Vec::new();
    let mut end_of_options = false;
    for token in &tokens[1..] {
        if !end_of_options && token == "--" {
            end_of_options = true;
            continue;
        }
        if !end_of_options && token.starts_with("--") {
            match token.as_str() {
                "--recursive" => recursive = true,
                "--force" => force = true,
                _ => {}
            }
        } else if !end_of_options && token.starts_with('-') && token.len() > 1 {
            for flag in token[1..].chars() {
                match flag {
                    'r' | 'R' => recursive = true,
                    'f' => force = true,
                    _ => {}
                }
            }
        } else {
            targets.push(token);
        }
    }
    if !(recursive && force) {
        return None;
    }
    let root = targets.iter().any(|target| rm_target_is_root_like(target));
    let home = targets.iter().any(|target| rm_target_is_home_like(target));
    if root {
        Some("rm -rf /".to_string())
    } else if home {
        Some("rm -rf ~".to_string())
    } else {
        None
    }
}

fn push_command_shape_variants(tokens: &[String], out: &mut Vec<String>) {
    push_unique(out, &tokens.join(" "));
    let mut basename_tokens = tokens.to_vec();
    basename_tokens[0] = executable_basename(&tokens[0]);
    push_unique(out, &basename_tokens.join(" "));
    if let Some(git) = git_subcommand_tokens(&basename_tokens) {
        push_unique(out, &git.join(" "));
    }
    if let Some(rm) = canonical_rm_variant(&basename_tokens) {
        push_unique(out, &rm);
    }
    if let Some(rm) = shell_paths::canonical_powershell_rm_variant(&basename_tokens) {
        push_unique(out, &rm);
    }
}

/// Remove one leading wrapper (`sudo`, `env`, `timeout`, `xargs`, ...) and
/// environment assignments. Returns a new token list when something changed.
fn strip_one_wrapper(tokens: &[String]) -> Option<Vec<String>> {
    let mut index = 0usize;
    while index < tokens.len() && is_env_assignment(&tokens[index]) {
        index += 1;
    }
    if index >= tokens.len() {
        return None;
    }
    let wrapper = executable_basename(&tokens[index]);
    let takes_arg_options: &[&str] = match wrapper.as_str() {
        "sudo" | "doas" => &["-u", "-g", "-h", "-p", "-C", "-T", "-r", "-t", "-U"],
        "env" => &["-u", "-C", "-S"],
        "nice" => &["-n"],
        "ionice" => &["-c", "-n", "-p"],
        "stdbuf" => &["-i", "-o", "-e"],
        "timeout" => &["-s", "-k", "--signal", "--kill-after"],
        "xargs" => &["-I", "-n", "-L", "-P", "-d", "-s", "-E", "-a"],
        "time" | "nohup" | "exec" | "command" | "builtin" => &[],
        // `NAME=value command` runs `command`.
        _ => return (index > 0).then(|| tokens[index..].to_vec()),
    };
    let mut next = index + 1;
    while next < tokens.len() {
        let token = &tokens[next];
        if is_env_assignment(token) {
            next += 1;
            continue;
        }
        if token == "--" {
            next += 1;
            break;
        }
        if token.starts_with('-') && token != "-" {
            let option_name = token.split('=').next().unwrap_or(token);
            next += 1;
            if takes_arg_options.contains(&option_name)
                && !token.contains('=')
                && next < tokens.len()
            {
                next += 1;
            }
            continue;
        }
        break;
    }
    // `timeout` and `nice`/`xargs` style wrappers consume positional arguments.
    match wrapper.as_str() {
        "timeout" => {
            if next < tokens.len() {
                next += 1;
            }
        }
        "nice" => {
            if next < tokens.len() && tokens[next].starts_with('-') {
                next += 1;
            }
        }
        "xargs" => {
            // After options, the next token is the executable itself; keep it.
        }
        _ => {}
    }
    if next >= tokens.len() {
        return None;
    }
    Some(tokens[next..].to_vec())
}

/// Extract the inner command string from `sh -c "..."`, `cmd /c ...`,
/// `powershell -Command ...` and `eval ...`.
fn shell_wrapped_inner(tokens: &[String]) -> Option<String> {
    let first = executable_basename(tokens.first()?);
    if matches!(
        first.as_str(),
        "sh" | "bash" | "zsh" | "dash" | "ksh" | "ash" | "fish"
    ) {
        for (index, token) in tokens.iter().enumerate().skip(1) {
            if token == "-c" || token == "--command" {
                return tokens.get(index + 1).cloned();
            }
            if token.starts_with('-')
                && !token.starts_with("--")
                && token.len() > 1
                && token[1..].contains('c')
            {
                return tokens.get(index + 1).cloned();
            }
        }
        return None;
    }
    if first == "cmd" {
        for (index, token) in tokens.iter().enumerate().skip(1) {
            if token.eq_ignore_ascii_case("/c") || token.eq_ignore_ascii_case("/k") {
                let rest = tokens[index + 1..].join(" ");
                if !rest.trim().is_empty() {
                    return Some(rest);
                }
            }
        }
        return None;
    }
    if first == "powershell" || first == "pwsh" {
        for (index, token) in tokens.iter().enumerate().skip(1) {
            if token.eq_ignore_ascii_case("-command")
                || token.eq_ignore_ascii_case("-c")
                || token.eq_ignore_ascii_case("/command")
            {
                return tokens.get(index + 1).cloned();
            }
        }
        return None;
    }
    if first == "eval" {
        let rest = tokens[1..].join(" ");
        if !rest.trim().is_empty() {
            return Some(rest);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use kern_core::config::PolicyRule;

    fn policy_with(
        protected: &[&str],
        restricted: &[&str],
        approval: &[&str],
        dependencies: &[&str],
        rules: Vec<PolicyRule>,
    ) -> PolicySection {
        PolicySection {
            protected_paths: protected.iter().map(|s| s.to_string()).collect(),
            restricted_commands: restricted.iter().map(|s| s.to_string()).collect(),
            approval_commands: approval.iter().map(|s| s.to_string()).collect(),
            restricted_dependencies: dependencies.iter().map(|s| s.to_string()).collect(),
            rules,
        }
    }

    fn evaluate(engine: &PolicyEngine, kind: ActionKind, target: &str) -> PolicyDecision {
        engine.evaluate(&Action::new(kind, target))
    }

    #[test]
    fn protected_directories_cannot_be_removed_as_a_whole() {
        let engine = PolicyEngine::new(&PolicySection::default()).unwrap();
        for command in [
            "rm -rf .git",
            "rm -rf sub/.git/",
            "mv .git old",
            "Remove-Item .git -Recurse",
        ] {
            let decision = evaluate(&engine, ActionKind::Command, command);
            assert_eq!(decision.effect, Effect::Deny, "{command}");
        }
        assert_eq!(
            evaluate(&engine, ActionKind::FileDelete, ".git").effect,
            Effect::Deny
        );
        for command in ["rm -rf .github", "rm .gitignore", "rm -rf target"] {
            let decision = evaluate(&engine, ActionKind::Command, command);
            assert_eq!(decision.effect, Effect::Allow, "{command}");
        }
    }

    #[test]
    fn protected_paths_deny_writes_and_deletes() {
        let section = policy_with(&[".env", "**/.env", "config/*.toml"], &[], &[], &[], vec![]);
        let engine = PolicyEngine::new(&section).unwrap();

        let nested = evaluate(&engine, ActionKind::FileWrite, "config/.env");
        assert_eq!(nested.effect, Effect::Deny);
        assert!(!nested.permits_execution);
        assert_eq!(nested.action_kind, ActionKind::FileWrite);
        assert_eq!(nested.target, "config/.env");
        assert_eq!(nested.matched_rules.len(), 1);
        assert_eq!(nested.matched_rules[0].rule_id, "protected_paths");
        assert_eq!(nested.matched_rules[0].effect, RuleEffect::Deny);
        assert_eq!(nested.matched_rules[0].detail, "**/.env");
        assert_eq!(nested.reason, "denied by protected_paths (**/.env)");
        assert!(!nested.audit_only);

        // `**/` patterns also match at the project root.
        let root = evaluate(&engine, ActionKind::FileDelete, ".env");
        assert_eq!(root.effect, Effect::Deny);
        assert!(!root.permits_execution);
        let details: Vec<&str> = root
            .matched_rules
            .iter()
            .map(|rule| rule.detail.as_str())
            .collect();
        assert_eq!(details, vec![".env", "**/.env"]);

        // Windows separators are normalized before matching.
        let windows = evaluate(&engine, ActionKind::FileWrite, "config\\settings.toml");
        assert_eq!(windows.effect, Effect::Deny);
        assert_eq!(windows.target, "config/settings.toml");
        assert_eq!(windows.matched_rules[0].detail, "config/*.toml");

        let allowed = evaluate(&engine, ActionKind::FileWrite, "src/lib.rs");
        assert_eq!(allowed.effect, Effect::Allow);
        assert!(allowed.permits_execution);
        assert!(allowed.matched_rules.is_empty());
        assert_eq!(allowed.reason, "no policy rule matched");
    }

    #[test]
    fn restricted_commands_are_denied_including_compounds_and_sudo() {
        let engine = PolicyEngine::new(&PolicySection::default()).unwrap();

        let direct = evaluate(&engine, ActionKind::Command, "rm -rf /");
        assert_eq!(direct.effect, Effect::Deny);
        assert_eq!(direct.matched_rules[0].rule_id, "restricted_commands");
        assert_eq!(direct.matched_rules[0].detail, "rm -rf /");

        let compound = evaluate(&engine, ActionKind::Command, "cd / && rm -rf /");
        assert_eq!(compound.effect, Effect::Deny);
        assert!(compound
            .matched_rules
            .iter()
            .any(|rule| rule.rule_id == "restricted_commands" && rule.detail == "rm -rf /"));

        let piped = evaluate(&engine, ActionKind::Command, "echo hi | sudo rm -rf /");
        assert_eq!(piped.effect, Effect::Deny);

        let sudo = evaluate(&engine, ActionKind::Command, "sudo rm -rf /");
        assert_eq!(sudo.effect, Effect::Deny);

        let newline = evaluate(&engine, ActionKind::Command, "echo hi\nrm -rf /");
        assert_eq!(newline.effect, Effect::Deny);

        let harmless = evaluate(&engine, ActionKind::Command, "ls -la");
        assert_eq!(harmless.effect, Effect::Allow);
        assert!(harmless.matched_rules.is_empty());
        assert_eq!(harmless.reason, "no policy rule matched");
    }

    #[test]
    fn approval_commands_use_segments_and_normalized_whitespace() {
        let engine = PolicyEngine::new(&PolicySection::default()).unwrap();

        let push = evaluate(&engine, ActionKind::Command, "git   push origin main");
        assert_eq!(push.effect, Effect::RequireApproval);
        assert!(!push.permits_execution);
        assert_eq!(push.target, "git push origin main");
        assert_eq!(push.matched_rules[0].rule_id, "approval_commands");
        assert_eq!(push.matched_rules[0].detail, "git push*");

        let chained = evaluate(
            &engine,
            ActionKind::Command,
            "echo ok; git push origin main",
        );
        assert_eq!(chained.effect, Effect::RequireApproval);

        let sudo = evaluate(&engine, ActionKind::Command, "sudo git push origin main");
        assert_eq!(sudo.effect, Effect::RequireApproval);

        let deploy = evaluate(&engine, ActionKind::Command, "deploy staging");
        assert_eq!(deploy.effect, Effect::RequireApproval);
    }

    #[test]
    fn command_evasions_through_wrappers_paths_options_and_substitutions_are_detected() {
        let engine = PolicyEngine::new(&PolicySection::default()).unwrap();

        for command in [
            "/bin/rm -rf /",
            "rm -rf --no-preserve-root /",
            "rm -r -f /",
            "rm --recursive --force /",
            "sudo sh -c \"rm -rf /\"",
            "bash -lc 'rm -rf /'",
            "sh -c 'rm -rf ~'",
            "sleep 1 & rm -rf /",
            "echo $(rm -rf /)",
            "echo `rm -rf /`",
            "\"rm\" -rf /",
            "r\\m -rf /",
            "env FOO=1 rm -rf /",
            "command rm -rf /",
            "timeout 5 rm -rf /",
            "xargs rm -rf /",
            "echo hi 2>&1\nrm -rf /",
            "rm -rf C:\\",
            "eval \"rm -rf /\"",
        ] {
            let decision = evaluate(&engine, ActionKind::Command, command);
            assert_eq!(
                decision.effect,
                Effect::Deny,
                "expected deny for `{command}`, got {:?}",
                decision.effect
            );
        }

        for command in [
            "git -C . push origin main",
            "git -c user.name=x push origin main",
            "git --no-pager push origin main",
            "/usr/bin/git push origin main",
            "bash -c \"git push origin main\"",
            "sudo env FOO=1 deploy production",
            "echo ok && git -C repo push origin main",
            "pwsh -Command \"git push origin main\"",
        ] {
            let decision = evaluate(&engine, ActionKind::Command, command);
            assert_eq!(
                decision.effect,
                Effect::RequireApproval,
                "expected approval for `{command}`, got {:?}",
                decision.effect
            );
        }

        // Quoted separators and harmless commands stay allowed.
        for command in [
            "echo \"rm -rf / && git push\"",
            "git status",
            "rm -rf ./build",
            "ls -la",
        ] {
            let decision = evaluate(&engine, ActionKind::Command, command);
            assert_eq!(
                decision.effect,
                Effect::Allow,
                "expected allow for `{command}`, got {:?}",
                decision.effect
            );
        }
    }

    #[test]
    fn shell_commands_writing_or_deleting_protected_paths_are_denied() {
        let engine = PolicyEngine::new(&PolicySection::default()).unwrap();

        let denied_posix = [
            "echo x > .env",
            "echo x >> .env",
            "echo x 2> .env",
            "echo x 2>>.env",
            "echo x &> .env",
            "echo x >| .env",
            "echo x > ./.env",
            "echo x > .\\.env",
            "echo x > /repo/.env",
            "echo x > C:\\repo\\.env",
            "rm .env",
            "rm -f -- .env",
            "rmdir .env",
            "unlink .env",
            "shred -u .env",
            "truncate -s 0 .env",
            "touch .env",
            "tee .env",
            "echo x | tee -a .env",
            "mv .env other.txt",
            "mv other.txt .env",
            "mv -t dir .env",
            "cp other.txt .env",
            "sed -i 's/a/b/' .env",
            "sed -i.bak 's/a/b/' .env",
            "sed -i -e 's/a/b/' .env",
            "sudo rm .env",
            "env FOO=1 rm .env",
            "bash -c 'rm .env'",
            "bash -c 'echo x > .env'",
            "echo $(rm .env)",
            "rm .git/config",
            "echo x > .git/HEAD",
            "rm certs/server.pem",
        ];
        for command in denied_posix {
            let decision = evaluate(&engine, ActionKind::Command, command);
            assert_eq!(
                decision.effect,
                Effect::Deny,
                "expected deny for `{command}`, got {decision:?}"
            );
            assert!(
                decision.matched_rules.iter().any(
                    |rule| rule.rule_id == "protected_paths" && rule.effect == RuleEffect::Deny
                ),
                "expected protected_paths match for `{command}`, got {decision:?}"
            );
        }

        let denied_powershell = [
            "Remove-Item .env",
            "Remove-Item -Path .env",
            "Remove-Item -LiteralPath .\\.env",
            "remove-item -path C:\\repo\\.env",
            "Remove-Item -Recurse -Force .env",
            "ri .env",
            "del .env",
            "erase .env",
            "rd .env",
            "Set-Content -Path .env -Value x",
            "Set-Content .env x",
            "sc .env x",
            "Add-Content -Path .env -Value x",
            "Add-Content .env x",
            "ac .env x",
            "Clear-Content -Path .env",
            "Clear-Content .env",
            "Out-File -FilePath .env",
            "Out-File .env",
            "echo x | Out-File .env",
            "Move-Item .env other.txt",
            "Move-Item other.txt .env",
            "Move-Item -Path .env -Destination other.txt",
            "Move-Item -Path other.txt -Destination .env",
            "mi .env other.txt",
            "move .env other.txt",
            "Copy-Item other.txt .env",
            "Copy-Item -Path other.txt -Destination .env",
            "Copy-Item -Path other.txt .env",
            "cpi other.txt .env",
            "copy other.txt .env",
            "Rename-Item .env other.txt",
            "Rename-Item -Path config.txt -NewName .env",
            "New-Item .env",
            "New-Item -Path .env -ItemType File",
            "New-Item -Path dir -Name .env",
            "powershell -Command \"Remove-Item -Path .env\"",
            "pwsh -Command \"Set-Content -Path .env -Value x\"",
            "echo x > .\\.env",
        ];
        for command in denied_powershell {
            let decision = evaluate(&engine, ActionKind::Command, command);
            assert_eq!(
                decision.effect,
                Effect::Deny,
                "expected deny for `{command}`, got {decision:?}"
            );
            assert!(
                decision.matched_rules.iter().any(
                    |rule| rule.rule_id == "protected_paths" && rule.effect == RuleEffect::Deny
                ),
                "expected protected_paths match for `{command}`, got {decision:?}"
            );
        }
    }

    #[test]
    fn shell_commands_that_only_mention_or_read_protected_paths_stay_allowed() {
        let engine = PolicyEngine::new(&PolicySection::default()).unwrap();
        let allowed = [
            "cat .env",
            "echo \".env > x\"",
            "git commit -m \"remove .env; rm .env\"",
            "grep -r \".env\" src",
            "cp .env.example out.txt",
            "cargo test 2>&1",
            "ls > /dev/null",
            "echo \"a > b\"",
            "cat <<EOF > README.md\n.env\nRemove-Item .env\nEOF\n",
            "cat <<'EOF'\n.env\nEOF\n",
            "git status",
            "rm -rf target",
            "Remove-Item -Recurse target",
            "echo x > src/env.rs",
            "echo x > $null",
            "echo x > NUL",
            "sed 's/a/b/' .env",
            "Set-Content out.txt \".env\"",
            "Set-Content -Path out.txt .env",
            "Out-File -FilePath out.txt -InputObject .env",
            "Copy-Item .env.example out.txt",
            "Copy-Item -Path .env.example -Destination out.txt",
            "Move-Item target1 target2",
            "Rename-Item config.txt config.bak",
            "New-Item -Path out.txt -Value .env",
            "Get-Content .env",
        ];
        for command in allowed {
            let decision = evaluate(&engine, ActionKind::Command, command);
            assert_eq!(
                decision.effect,
                Effect::Allow,
                "expected allow for `{command}`, got {decision:?}"
            );
            assert!(
                decision.matched_rules.is_empty(),
                "expected no matched rules for `{command}`, got {decision:?}"
            );
        }
    }

    #[test]
    fn hardened_shell_guard_verdicts_with_default_policy() {
        let engine = PolicyEngine::new(&PolicySection::default()).unwrap();

        let allowed = [
            "rm -rf /tmp/build",
            "rm -rf /home/me/proj/target",
            "rm -rf \"C:/work/x/target\"",
            "touch .env.example",
            "echo FOO= >> .env.example",
            "mv .env.example .env.sample",
            "echo x > .env.template",
            "echo x > .env.dist",
            "rm -f .git/index.lock",
            "ls # > .env",
            "echo ok # ; rm -rf /",
            "echo foo#bar",
            "echo hi # rm .env",
            "rm -rf .gitlab",
            "rm -rf *",
            "git rm --cached .env",
            "git clean -n",
            "cat .env",
            "git commit -m \"remove .env; rm .env\"",
            "cat <<EOF\nrm .env\nEOF\n",
            "cargo test 2>&1 | tail",
            "awk '$1 > 3' f",
            "node -e \"a => b\"",
            "diff <(a) <(b)",
            "git add . && git status",
            "rm -rf node_modules dist",
            "find . -name \"*.tmp\" -delete",
            "curl https://x/.env.example",
            "docker run --env-file .env x",
        ];
        for command in allowed {
            let decision = evaluate(&engine, ActionKind::Command, command);
            assert_eq!(
                decision.effect,
                Effect::Allow,
                "expected allow for `{command}`, got {decision:?}"
            );
        }

        let denied = [
            "find . -name .env -delete",
            "find . -name \".env*\" -exec rm {} \\;",
            "git checkout -- .env",
            "git restore .env",
            "git rm .env",
            "(rm .env)",
            "{ rm .env; }",
            "if true; then rm .env; fi",
            "for f in a; do rm .env; done",
            "curl -o .env URL",
            "curl --output .env URL",
            "wget -O .env URL",
            "dd if=x of=.env",
            "perl -pi -e s/a/b/ .env",
            "rm .env*",
            "rm -rf .",
            "rm -rf ./",
            "rm -rf $HOME",
            "rm -rf $HOME/",
            "rm -rf \"${HOME}\"",
            "rm -rf ~/",
            "Get-ChildItem -Filter .env | Remove-Item",
            "Remove-Item -Recurse -Force $env:USERPROFILE",
            "Remove-Item -Recurse -Force $HOME",
            "Remove-Item .env*",
            "cp .env.example .env",
            "rm -rf .git",
            "mv .git x",
            "rm -rf ~",
            "rm -rf /",
            "echo foo#bar > .env",
        ];
        for command in denied {
            let decision = evaluate(&engine, ActionKind::Command, command);
            assert_eq!(
                decision.effect,
                Effect::Deny,
                "expected deny for `{command}`, got {decision:?}"
            );
        }

        for command in ["git clean -fdx", "git clean -xfd", "git reset --hard"] {
            let decision = evaluate(&engine, ActionKind::Command, command);
            assert_eq!(
                decision.effect,
                Effect::RequireApproval,
                "expected approval for `{command}`, got {decision:?}"
            );
        }
    }

    #[test]
    fn assignments_links_and_piped_items_do_not_hide_an_action() {
        let engine = PolicyEngine::new(&PolicySection::default()).unwrap();
        for command in [
            "FOO=1 git push",
            "A=1 B=2 sudo git push",
            "FOO=1 rm .env",
            "ln -sf other .env",
            "Get-Item .env | Remove-Item",
        ] {
            let decision = evaluate(&engine, ActionKind::Command, command);
            assert_ne!(decision.effect, Effect::Allow, "{command}");
        }
        for command in ["FOO=1 cargo test", "FOO=1", "ln -s a b", "Get-Item .env"] {
            let decision = evaluate(&engine, ActionKind::Command, command);
            assert_eq!(decision.effect, Effect::Allow, "{command}");
        }
    }

    #[test]
    fn env_example_templates_are_writable_but_real_env_files_are_protected() {
        let engine = PolicyEngine::new(&PolicySection::default()).unwrap();
        for path in [
            ".env.example",
            ".env.template",
            ".env.dist",
            ".env.sample",
            "config/.env.example",
            "nested/.env.template",
        ] {
            for kind in [ActionKind::FileWrite, ActionKind::FileDelete] {
                let decision = evaluate(&engine, kind, path);
                assert_eq!(
                    decision.effect,
                    Effect::Allow,
                    "expected allow for {kind} `{path}`, got {decision:?}"
                );
            }
        }
        for path in [".env", ".env.local", ".env.production", "config/.env"] {
            for kind in [ActionKind::FileWrite, ActionKind::FileDelete] {
                let decision = evaluate(&engine, kind, path);
                assert_eq!(
                    decision.effect,
                    Effect::Deny,
                    "expected deny for {kind} `{path}`, got {decision:?}"
                );
            }
        }
    }

    #[test]
    fn protected_absolute_command_paths_match_doublestar_patterns() {
        let engine = PolicyEngine::new(&policy_with(&["**/.env"], &[], &[], &[], vec![])).unwrap();
        for command in [
            "echo x > .env",
            "echo x > ./.env",
            "echo x > /repo/project/.env",
            "echo x > C:\\repo\\project\\.env",
            "Remove-Item -LiteralPath C:\\repo\\project\\.env",
            "Remove-Item -LiteralPath .\\.env",
        ] {
            let decision = evaluate(&engine, ActionKind::Command, command);
            assert_eq!(
                decision.effect,
                Effect::Deny,
                "expected deny for `{command}`, got {decision:?}"
            );
            assert_eq!(decision.matched_rules[0].rule_id, "protected_paths");
            assert_eq!(decision.matched_rules[0].detail, "**/.env");
        }
        let allowed = evaluate(&engine, ActionKind::Command, "echo x > src/env.rs");
        assert_eq!(allowed.effect, Effect::Allow);
    }

    #[test]
    fn powershell_root_deletes_are_denied_as_canonical_rm() {
        let engine = PolicyEngine::new(&PolicySection::default()).unwrap();
        for (command, detail) in [
            ("Remove-Item -Recurse -Force C:\\", "rm -rf /"),
            ("Remove-Item -Recurse -Force /", "rm -rf /"),
            ("Remove-Item -Recurse -Force C:/", "rm -rf /"),
            ("Remove-Item -Path C:\\ -Recurse -Force", "rm -rf /"),
            ("ri -Recurse -Force C:\\", "rm -rf /"),
            ("del -Recurse -Force /", "rm -rf /"),
            ("Remove-Item -Recurse -Force ~", "rm -rf ~"),
            ("Remove-Item -Recurse -Force ~/", "rm -rf ~"),
            ("Remove-Item -Recurse -Force $HOME", "rm -rf ~"),
            (
                "powershell -Command \"Remove-Item -Recurse -Force C:\\\\\"",
                "rm -rf /",
            ),
        ] {
            let decision = evaluate(&engine, ActionKind::Command, command);
            assert_eq!(
                decision.effect,
                Effect::Deny,
                "expected deny for `{command}`, got {decision:?}"
            );
            assert!(
                decision
                    .matched_rules
                    .iter()
                    .any(|rule| { rule.rule_id == "restricted_commands" && rule.detail == detail }),
                "expected restricted rule `{detail}` for `{command}`, got {decision:?}"
            );
        }

        for command in [
            "Remove-Item -Recurse -Force target",
            "Remove-Item -Recurse target",
            "Remove-Item -Force target",
            "Remove-Item -Recurse -Force C:\\repo",
            "Remove-Item -Path target",
        ] {
            let decision = evaluate(&engine, ActionKind::Command, command);
            assert_ne!(
                decision.effect,
                Effect::Deny,
                "did not expect root-delete denial for `{command}`, got {decision:?}"
            );
        }
    }

    #[test]
    fn deny_wins_over_approval_for_force_push() {
        let engine = PolicyEngine::new(&PolicySection::default()).unwrap();
        let force = evaluate(&engine, ActionKind::Command, "git push --force origin main");
        assert_eq!(force.effect, Effect::Deny);
        assert!(!force.permits_execution);
        let ids: Vec<&str> = force
            .matched_rules
            .iter()
            .map(|rule| rule.rule_id.as_str())
            .collect();
        assert_eq!(ids, vec!["restricted_commands", "approval_commands"]);
        assert_eq!(
            force.reason,
            "denied by restricted_commands (git push --force*)"
        );
    }

    #[test]
    fn restricted_dependencies_are_case_insensitive() {
        let section = policy_with(&[], &[], &[], &["lodash*", "evil-pkg", "@bad/*"], vec![]);
        let engine = PolicyEngine::new(&section).unwrap();

        let padded = evaluate(&engine, ActionKind::DependencyAdd, "  LODASH  ");
        assert_eq!(padded.effect, Effect::Deny);
        assert_eq!(padded.target, "lodash");
        assert_eq!(padded.matched_rules[0].rule_id, "restricted_dependencies");
        assert_eq!(padded.matched_rules[0].detail, "lodash*");

        let exact = evaluate(&engine, ActionKind::DependencyAdd, "Evil-Pkg");
        assert_eq!(exact.effect, Effect::Deny);

        let scoped = evaluate(&engine, ActionKind::DependencyAdd, "@bad/thing");
        assert_eq!(scoped.effect, Effect::Deny);

        let allowed = evaluate(&engine, ActionKind::DependencyAdd, "serde");
        assert_eq!(allowed.effect, Effect::Allow);
        assert!(allowed.permits_execution);
        assert!(allowed.matched_rules.is_empty());

        // A wildcard restricts scoped packages too; `*` is not limited by `/`.
        let star = PolicyEngine::new(&policy_with(&[], &[], &[], &["*"], vec![])).unwrap();
        let scoped_star = evaluate(&star, ActionKind::DependencyAdd, "@scope/pkg");
        assert_eq!(scoped_star.effect, Effect::Deny);
        assert_eq!(scoped_star.matched_rules[0].detail, "*");
    }

    #[test]
    fn deploy_and_network_have_no_builtin_restrictions() {
        let engine = PolicyEngine::new(&PolicySection::default()).unwrap();
        let deploy = evaluate(&engine, ActionKind::Deploy, "production");
        assert_eq!(deploy.effect, Effect::Allow);
        assert!(deploy.matched_rules.is_empty());
        assert_eq!(deploy.reason, "no policy rule matched");

        let network = evaluate(&engine, ActionKind::Network, "https://example.com");
        assert_eq!(network.effect, Effect::Allow);
        assert!(network.matched_rules.is_empty());
    }

    #[test]
    fn explicit_rules_apply_with_wildcards_and_globs() {
        let rules = vec![
            PolicyRule::new(
                "allow-example",
                "Allow example API",
                "network",
                "*.example.com",
                "allow",
            ),
            PolicyRule::new("audit-deploy", "Audit deploys", "deploy", "*", "audit"),
            PolicyRule::new("audit-network", "Audit all network", "*", "", "audit"),
            PolicyRule::new(
                "deny-network",
                "Deny internal hosts",
                "network",
                "internal.*",
                "deny",
            ),
        ];
        let engine = PolicyEngine::new(&policy_with(&[], &[], &[], &[], rules)).unwrap();

        let allowed = evaluate(&engine, ActionKind::Network, "api.example.com");
        assert_eq!(allowed.effect, Effect::Allow);
        assert!(allowed.permits_execution);
        assert!(!allowed.audit_only);
        assert_eq!(allowed.reason, "allowed by allow-example (*.example.com)");
        assert_eq!(allowed.matched_rules.len(), 2);
        assert_eq!(allowed.matched_rules[0].rule_id, "allow-example");
        assert_eq!(allowed.matched_rules[1].rule_id, "audit-network");

        let denied = evaluate(&engine, ActionKind::Network, "internal.corp");
        assert_eq!(denied.effect, Effect::Deny);
        assert_eq!(denied.reason, "denied by deny-network (internal.*)");

        let audited = evaluate(&engine, ActionKind::Network, "other.org");
        assert_eq!(audited.effect, Effect::Allow);
        assert!(audited.permits_execution);
        assert!(audited.audit_only);
        assert_eq!(audited.reason, "audit only: audit-network");

        let deploy = evaluate(&engine, ActionKind::Deploy, "production");
        assert_eq!(deploy.effect, Effect::Allow);
        assert!(deploy.audit_only);
        assert_eq!(deploy.matched_rules.len(), 2);
        assert_eq!(deploy.matched_rules[0].rule_id, "audit-deploy");
        assert_eq!(deploy.matched_rules[1].rule_id, "audit-network");

        // The wildcard-action, catch-all-target audit rule also observes file
        // writes, but never blocks them.
        let write = evaluate(&engine, ActionKind::FileWrite, "src/lib.rs");
        assert_eq!(write.effect, Effect::Allow);
        assert!(write.permits_execution);
        assert!(write.audit_only);
        assert_eq!(write.matched_rules.len(), 1);
        assert_eq!(write.matched_rules[0].rule_id, "audit-network");
    }

    #[test]
    fn explicit_rule_precedence_deny_then_approval_then_allow() {
        let rules = vec![
            PolicyRule::new(
                "allow-secrets",
                "Allow writing",
                "file_write",
                "secrets/*",
                "allow",
            ),
            PolicyRule::new(
                "approve-secrets",
                "Approve writing",
                "file_write",
                "secrets/*",
                "require_approval",
            ),
            PolicyRule::new(
                "audit-secrets",
                "Audit writing",
                "file_write",
                "secrets/*",
                "audit",
            ),
        ];
        let engine = PolicyEngine::new(&policy_with(&[], &[], &[], &[], rules.clone())).unwrap();

        let approval = evaluate(&engine, ActionKind::FileWrite, "secrets/prod.json");
        assert_eq!(approval.effect, Effect::RequireApproval);
        assert!(!approval.permits_execution);
        assert!(!approval.audit_only);
        assert_eq!(
            approval.reason,
            "approval required by approve-secrets (secrets/*)"
        );

        let mut with_deny = rules;
        with_deny.push(PolicyRule::new(
            "deny-secrets",
            "Deny writing",
            "file_write",
            "secrets/*",
            "deny",
        ));
        let engine = PolicyEngine::new(&policy_with(&[], &[], &[], &[], with_deny)).unwrap();
        let denied = evaluate(&engine, ActionKind::FileWrite, "secrets/prod.json");
        assert_eq!(denied.effect, Effect::Deny);
        assert!(!denied.permits_execution);
        assert!(!denied.audit_only);
        assert_eq!(denied.reason, "denied by deny-secrets (secrets/*)");
        let ids: Vec<&str> = denied
            .matched_rules
            .iter()
            .map(|rule| rule.rule_id.as_str())
            .collect();
        assert_eq!(
            ids,
            vec![
                "allow-secrets",
                "approve-secrets",
                "audit-secrets",
                "deny-secrets"
            ]
        );

        // Structure of the action kind is respected: a delete does not match
        // the write-only rules.
        let delete = evaluate(&engine, ActionKind::FileDelete, "secrets/prod.json");
        assert_eq!(delete.effect, Effect::Allow);
        assert!(delete.matched_rules.is_empty());
    }

    #[test]
    fn explicit_rule_command_matches_normalized_variants() {
        let rules = vec![PolicyRule::new(
            "no-sudo-curl",
            "Deny curl via sudo",
            "command",
            "curl *",
            "deny",
        )];
        let engine = PolicyEngine::new(&policy_with(&[], &[], &[], &[], rules)).unwrap();
        assert_eq!(
            evaluate(&engine, ActionKind::Command, "sudo curl http://x").effect,
            Effect::Deny
        );
        assert_eq!(
            evaluate(&engine, ActionKind::Command, "echo hi && curl http://x").effect,
            Effect::Deny
        );
        assert_eq!(
            evaluate(&engine, ActionKind::Command, "echo curl").effect,
            Effect::Allow
        );
    }

    #[test]
    fn invalid_configuration_is_rejected() {
        let mut section = PolicySection::default();
        section.protected_paths.push("[".into());
        assert!(matches!(
            PolicyEngine::new(&section),
            Err(KernError::Config(_))
        ));

        let bad_target = vec![PolicyRule::new("bad", "d", "command", "[", "deny")];
        assert!(matches!(
            PolicyEngine::new(&policy_with(&[], &[], &[], &[], bad_target)),
            Err(KernError::Config(_))
        ));

        let bad_effect = vec![PolicyRule::new("bad", "d", "command", "*", "maybe")];
        assert!(matches!(
            PolicyEngine::new(&policy_with(&[], &[], &[], &[], bad_effect)),
            Err(KernError::Config(_))
        ));

        let bad_action = vec![PolicyRule::new("bad", "d", "teleport", "*", "deny")];
        assert!(matches!(
            PolicyEngine::new(&policy_with(&[], &[], &[], &[], bad_action)),
            Err(KernError::Config(_))
        ));

        let bad_command_glob = policy_with(&[], &["[bad"], &[], &[], vec![]);
        assert!(matches!(
            PolicyEngine::new(&bad_command_glob),
            Err(KernError::Config(_))
        ));
    }

    #[test]
    fn summary_and_rule_count_list_builtins_and_explicit_rules() {
        let section = PolicySection {
            restricted_dependencies: vec!["evil*".into()],
            rules: vec![PolicyRule::new(
                "r1",
                "Block telemetry",
                "network",
                "telemetry.*",
                "deny",
            )],
            ..PolicySection::default()
        };
        let engine = PolicyEngine::new(&section).unwrap();

        let expected = section.protected_paths.len()
            + section.restricted_commands.len()
            + section.approval_commands.len()
            + section.restricted_dependencies.len()
            + 1;
        assert_eq!(engine.rule_count(), expected);

        let summary = engine.summary();
        assert_eq!(summary.len(), expected);
        assert_eq!(summary[0].rule_id, "protected_paths");
        assert_eq!(summary[0].effect, RuleEffect::Deny);
        assert_eq!(summary[0].source, "builtin");
        assert!(summary[0].description.contains("`.env`"));
        let deps = &summary[expected - 2];
        assert_eq!(deps.rule_id, "restricted_dependencies");
        assert_eq!(deps.effect, RuleEffect::Deny);
        assert!(deps.description.contains("evil*"));
        let last = &summary[expected - 1];
        assert_eq!(last.rule_id, "r1");
        assert_eq!(last.description, "Block telemetry");
        assert_eq!(last.effect, RuleEffect::Deny);
        assert_eq!(last.source, "config");
    }

    #[test]
    fn effect_and_action_helpers_behave() {
        assert_eq!(Effect::Allow.as_str(), "allow");
        assert_eq!(Effect::RequireApproval.as_str(), "require_approval");
        assert_eq!(Effect::Deny.as_str(), "deny");
        assert_eq!(Effect::Deny.to_string(), "deny");
        assert!(Effect::Allow.permits_execution());
        assert!(!Effect::RequireApproval.permits_execution());
        assert!(!Effect::Deny.permits_execution());

        assert_eq!(
            "approval".parse::<RuleEffect>().unwrap(),
            RuleEffect::RequireApproval
        );
        assert_eq!(
            "require_approval".parse::<RuleEffect>().unwrap(),
            RuleEffect::RequireApproval
        );
        assert_eq!(
            "require-approval".parse::<RuleEffect>().unwrap(),
            RuleEffect::RequireApproval
        );
        assert_eq!("DENY".parse::<RuleEffect>().unwrap(), RuleEffect::Deny);
        assert_eq!("Allow".parse::<RuleEffect>().unwrap(), RuleEffect::Allow);
        assert_eq!("audit".parse::<RuleEffect>().unwrap(), RuleEffect::Audit);
        assert!("bogus".parse::<RuleEffect>().is_err());
        assert_eq!(RuleEffect::RequireApproval.to_string(), "require_approval");

        assert_eq!(
            serde_json::to_string(&Effect::RequireApproval).unwrap(),
            "\"require_approval\""
        );
        assert_eq!(
            serde_json::to_string(&RuleEffect::Audit).unwrap(),
            "\"audit\""
        );

        let action = Action::new(ActionKind::Network, "example.com")
            .with_session("ses_123")
            .with_metadata(serde_json::json!({"why": "docs"}));
        assert_eq!(action.session_id.as_deref(), Some("ses_123"));
        assert_eq!(action.metadata["why"], "docs");
    }

    #[test]
    fn decisions_round_trip_through_json() {
        let engine = PolicyEngine::new(&PolicySection::default()).unwrap();
        let decision = evaluate(&engine, ActionKind::Command, "cd / && rm -rf /");
        let json = serde_json::to_string(&decision).unwrap();
        assert!(json.contains("\"effect\":\"deny\""));
        assert!(json.contains("\"action_kind\":\"command\""));
        let parsed: PolicyDecision = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, decision);
    }

    #[test]
    fn segment_splitter_handles_separators() {
        assert_eq!(
            split_shell_segments(" a && b || c ; d | e \n f "),
            vec!["a", "b", "c", "d", "e", "f"]
        );
        assert_eq!(
            split_shell_segments("sleep 1 & echo done"),
            vec!["sleep 1", "echo done"]
        );
        assert_eq!(split_shell_segments("echo hi 2>&1"), vec!["echo hi 2>&1"]);
        assert_eq!(
            split_shell_segments("echo \"a && b\""),
            vec!["echo \"a && b\""]
        );
        assert_eq!(split_shell_segments("   "), Vec::<String>::new());
        assert_eq!(
            collapse_whitespace("  git \t push \n origin  "),
            "git push origin"
        );
        assert_eq!(
            strip_one_wrapper(&shell_tokens("sudo rm -rf /")),
            Some(vec!["rm".to_string(), "-rf".to_string(), "/".to_string()])
        );
        assert_eq!(strip_one_wrapper(&shell_tokens("rm -rf /")), None);
        assert_eq!(strip_one_wrapper(&shell_tokens("sudo ")), None);
    }
}
