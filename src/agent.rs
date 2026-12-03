//! Advisory runtime detection for CLI output ergonomics only.
//!
//! Environment variables and TTY state can be spoofed or inherited by child
//! processes; never use this module for security, authorization, or gate-bypass
//! decisions.

use std::io::IsTerminal;

/// Dedicated agent environment variables cleared by E2E tests so parent AI
/// sessions do not leak into clean-environment test assertions.
///
/// Tests that also isolate Kiro detection should remove `TERM_PROGRAM`
/// separately (without clearing `PATH`, which is needed to locate `git`).
pub const KNOWN_AGENT_ENV_VARS: &[&str] = &[
    "AI_AGENT",
    "CURSOR_AGENT",
    "CURSOR_EXTENSION_HOST_ROLE",
    "CURSOR_TRACE_ID",
    "KIMI_PLUGIN_ROOT",
    "GROK_PLUGIN_ROOT",
    "GROK_PLUGIN_DATA",
    "GEMINI_CLI",
    "CLINE_ACTIVE",
    "CODEX_SANDBOX",
    "CODEX_CI",
    "CODEX_THREAD_ID",
    "CODEX_SANDBOX_NETWORK_DISABLED",
    "ANTIGRAVITY_AGENT",
    "ANTIGRAVITY_CLI_ALIAS",
    "AUGMENT_AGENT",
    "OPENCODE_CLIENT",
    "OPENCODE",
    "GOOSE_PROVIDER",
    "JUNIE_DATA",
    "JUNIE_SHIM_PATH",
    "CLAUDE_CODE_IS_COWORK",
    "CLAUDECODE",
    "CLAUDE_CODE",
    "OPENCLAW_SHELL",
    "COPILOT_MODEL",
    "COPILOT_ALLOW_ALL",
    "COPILOT_GITHUB_TOKEN",
    "REPL_ID",
];

/// Detect whether the current process appears to run inside an AI coding agent.
pub fn detect_agent() -> Option<String> {
    detect_agent_with(|k| std::env::var(k).ok(), std::io::stdout().is_terminal())
}

/// Pure, dependency-injected agent detection over an environment lookup and
/// stdout TTY flag.
///
/// Evaluation order:
/// 1. `AI_AGENT` standard variable (trimmed; empty/whitespace falls through).
/// 2. Explicit agent execution markers (specific-before-general), independent of TTY.
/// 3. Broad IDE/shell markers that may leak into human integrated terminals,
///    gated on `!is_tty` to prevent misdetecting interactive human runs.
pub fn detect_agent_with<F>(get_env: F, is_tty: bool) -> Option<String>
where
    F: Fn(&str) -> Option<String>,
{
    let is_set = |key: &str| get_env(key).is_some_and(|v| !v.is_empty());

    // Pass 1: universal AI_AGENT convention takes top priority.
    if let Some(raw) = get_env("AI_AGENT") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }

    // Pass 2: explicit agent runtime markers (specific rules before general compatibility ones).
    if is_set("CURSOR_AGENT")
        || get_env("CURSOR_EXTENSION_HOST_ROLE").as_deref() == Some("agent-exec")
    {
        return Some("cursor-cli".to_owned());
    }
    if is_set("KIMI_PLUGIN_ROOT") {
        return Some("kimi".to_owned());
    }
    if is_set("GROK_PLUGIN_ROOT") || is_set("GROK_PLUGIN_DATA") {
        return Some("grok".to_owned());
    }
    if is_set("GEMINI_CLI") {
        return Some("gemini-cli".to_owned());
    }
    if is_set("CLINE_ACTIVE") {
        return Some("cline".to_owned());
    }
    if is_set("CODEX_SANDBOX")
        || is_set("CODEX_CI")
        || is_set("CODEX_THREAD_ID")
        || is_set("CODEX_SANDBOX_NETWORK_DISABLED")
    {
        return Some("codex-cli".to_owned());
    }
    if is_set("ANTIGRAVITY_AGENT") || is_set("ANTIGRAVITY_CLI_ALIAS") {
        return Some("antigravity".to_owned());
    }
    if is_set("AUGMENT_AGENT") {
        return Some("augment-cli".to_owned());
    }
    if is_set("OPENCODE_CLIENT") || is_set("OPENCODE") {
        return Some("opencode".to_owned());
    }
    if is_set("GOOSE_PROVIDER") {
        return Some("goose".to_owned());
    }
    if is_set("JUNIE_DATA") || is_set("JUNIE_SHIM_PATH") {
        return Some("junie".to_owned());
    }
    if is_set("CLAUDE_CODE_IS_COWORK") && (is_set("CLAUDECODE") || is_set("CLAUDE_CODE")) {
        return Some("claude-cowork".to_owned());
    }
    if is_set("CLAUDECODE") || is_set("CLAUDE_CODE") {
        return Some("claude-code".to_owned());
    }
    if is_set("OPENCLAW_SHELL") {
        return Some("openclaw".to_owned());
    }
    if is_set("COPILOT_MODEL") || is_set("COPILOT_ALLOW_ALL") {
        return Some("github-copilot".to_owned());
    }

    // Pass 3: broad IDE/shell markers can exist in a human terminal, so gate on !is_tty.
    if !is_tty {
        if is_set("CURSOR_TRACE_ID") {
            return Some("cursor".to_owned());
        }
        if is_set("COPILOT_GITHUB_TOKEN") {
            return Some("github-copilot".to_owned());
        }
        if get_env("TERM_PROGRAM").is_some_and(|v| v.to_ascii_lowercase().contains("kiro")) {
            return Some("kiro".to_owned());
        }
        if get_env("PATH").is_some_and(|v| v.contains(".pi/agent") || v.contains(".pi\\agent")) {
            return Some("pi".to_owned());
        }
        if is_set("REPL_ID") {
            return Some("replit".to_owned());
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::detect_agent_with;
    use std::collections::HashMap;

    fn detect_from(pairs: &[(&str, &str)], is_tty: bool) -> Option<String> {
        let map: HashMap<&str, &str> = pairs.iter().copied().collect();
        detect_agent_with(|k| map.get(k).map(|v| (*v).to_owned()), is_tty)
    }

    #[test]
    fn empty_environment_returns_none_regardless_of_tty() {
        assert_eq!(detect_from(&[], true), None);
        assert_eq!(detect_from(&[], false), None);
    }

    #[test]
    fn ai_agent_takes_top_priority_trims_and_falls_back_when_blank() {
        assert_eq!(
            detect_from(
                &[("AI_AGENT", "  custom-agent@2  "), ("CLAUDECODE", "1")],
                true
            ),
            Some("custom-agent@2".to_owned())
        );
        assert_eq!(
            detect_from(&[("AI_AGENT", "   \t  "), ("CLAUDECODE", "1")], true),
            Some("claude-code".to_owned())
        );
        assert_eq!(detect_from(&[("AI_AGENT", "")], false), None);
    }

    #[test]
    fn specific_precedence_beats_generic_compatibility_markers() {
        assert_eq!(
            detect_from(
                &[("GROK_PLUGIN_DATA", "/tmp/grok"), ("CLAUDE_CODE", "1")],
                true
            ),
            Some("grok".to_owned())
        );
        assert_eq!(
            detect_from(&[("CLAUDE_CODE_IS_COWORK", "1"), ("CLAUDECODE", "1")], true),
            Some("claude-cowork".to_owned())
        );
        // Cowork flag alone without a Claude marker must not misfire.
        assert_eq!(detect_from(&[("CLAUDE_CODE_IS_COWORK", "1")], false), None);
    }

    #[test]
    fn explicit_agent_markers_match_with_or_without_tty() {
        for is_tty in [true, false] {
            assert_eq!(
                detect_from(&[("ANTIGRAVITY_AGENT", "1")], is_tty),
                Some("antigravity".to_owned())
            );
            assert_eq!(
                detect_from(&[("CODEX_CI", "1")], is_tty),
                Some("codex-cli".to_owned())
            );
            assert_eq!(
                detect_from(&[("CURSOR_EXTENSION_HOST_ROLE", "agent-exec")], is_tty),
                Some("cursor-cli".to_owned())
            );
            assert_eq!(
                detect_from(&[("CURSOR_EXTENSION_HOST_ROLE", "other")], is_tty),
                None
            );
        }
    }

    #[test]
    fn tty_gated_markers_prevent_human_terminal_false_positives() {
        let cases = [
            ("CURSOR_TRACE_ID", "trace-123", "cursor"),
            ("COPILOT_GITHUB_TOKEN", "sample-tok", "github-copilot"),
            ("TERM_PROGRAM", "Kiro", "kiro"),
            ("PATH", "/usr/local/bin:/opt/tools/.pi/agent/bin", "pi"),
            ("PATH", r"C:\tools\.pi\agent\bin;C:\Windows\System32", "pi"),
            ("REPL_ID", "repl-abc", "replit"),
        ];
        for (key, val, expected) in cases {
            assert_eq!(
                detect_from(&[(key, val)], true),
                None,
                "{key} must not trigger when stdout is an interactive TTY"
            );
            assert_eq!(
                detect_from(&[(key, val)], false),
                Some(expected.to_owned()),
                "{key} should match {expected} when stdout is non-TTY"
            );
        }
    }
}
