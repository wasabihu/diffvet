use crate::config::Config;
use crate::diff::{git_repo_root, parse_unified_diff, DiffTarget};
use crate::finding::Report;
use crate::rules::{vet_diffs, vet_repo};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// Unique substring used to identify and uninstall diffvet-managed hooks without touching others.
pub const DIFFVET_HOOK_MARKER: &str = "diffvet hook run";

const CLAUDE_STOP_COMMAND: &str = "diffvet hook run --protocol claude-stop";
const ANTIGRAVITY_STOP_COMMAND: &str = "diffvet hook run --protocol antigravity-stop";
const PRE_COMMIT_START_MARKER: &str = "# >>> diffvet hook start >>>";
const PRE_COMMIT_END_MARKER: &str = "# <<< diffvet hook end <<<";
const MAX_HOOK_STDIN_BYTES: u64 = 256 * 1024;
pub const DEFAULT_HOOK_MAX_FINDINGS: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HookAgent {
    #[value(name = "claude-code")]
    ClaudeCode,
    #[value(name = "antigravity")]
    Antigravity,
    #[value(name = "git-pre-commit")]
    GitPreCommit,
}

impl HookAgent {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Antigravity => "antigravity",
            Self::GitPreCommit => "git-pre-commit",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HookScope {
    Project,
    User,
}

impl HookScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::User => "user",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HookProtocol {
    #[value(name = "claude-stop")]
    ClaudeStop,
    #[value(name = "antigravity-stop")]
    AntigravityStop,
    #[value(name = "generic")]
    Generic,
}

#[derive(Debug, Clone)]
pub struct CheckRequest {
    pub repo: PathBuf,
    pub config: Option<PathBuf>,
    pub staged: bool,
    pub base: Option<String>,
    pub range: Option<String>,
    pub diff_file: Option<PathBuf>,
    pub fail_on_warn: bool,
    pub max_files: Option<usize>,
    pub allow: Vec<String>,
    pub require_signed: bool,
    pub strict_unwrap: bool,
    pub max_findings: Option<usize>,
}

/// Shared execution pipeline used by both `diffvet check` and `diffvet hook run`.
pub fn execute_check(req: &CheckRequest) -> Result<Report, String> {
    let mut report = if let Some(df) = &req.diff_file {
        let raw =
            fs::read_to_string(df).map_err(|e| format!("failed to read {}: {e}", df.display()))?;
        let mut cfg = Config::load_from_repo(&req.repo, req.config.as_deref())?;
        apply_overrides(&mut cfg, req);
        let parsed = parse_unified_diff(&raw);
        let mut sources = HashMap::new();
        for f in &parsed {
            if !f.is_deleted && !f.is_binary {
                if let Ok(s) = fs::read_to_string(req.repo.join(&f.new_path)) {
                    sources.insert(f.new_path.clone(), s);
                }
            }
        }
        vet_diffs(&parsed, &sources, &cfg, req.fail_on_warn)
    } else {
        let root = git_repo_root(&req.repo)?;
        let mut cfg = Config::load_from_repo(&root, req.config.as_deref())?;
        apply_overrides(&mut cfg, req);
        let target = if req.staged {
            DiffTarget::Staged
        } else if let Some(b) = &req.base {
            if b.trim().is_empty() {
                return Err("--base must not be empty".to_string());
            }
            DiffTarget::Base(b.clone())
        } else if let Some(r) = &req.range {
            if r.trim().is_empty() {
                return Err("--range must not be empty".to_string());
            }
            DiffTarget::Range(r.clone())
        } else {
            DiffTarget::WorkingTree
        };
        vet_repo(&root, &target, &cfg, req.fail_on_warn)?
    };

    if let Some(limit) = req.max_findings {
        report.truncate_findings(limit);
    }
    Ok(report)
}

fn apply_overrides(cfg: &mut Config, req: &CheckRequest) {
    if let Some(m) = req.max_files {
        cfg.scope.max_files = Some(m);
    }
    if !req.allow.is_empty() {
        cfg.scope.allow = req.allow.clone();
    }
    if req.require_signed {
        cfg.pr_hygiene.require_signed = true;
    }
    if req.strict_unwrap {
        cfg.slop_guard.strict_unwrap = true;
    }
}

#[derive(Debug, Default, Deserialize)]
struct HookStdinPayload {
    #[serde(default)]
    stop_hook_active: bool,
    #[serde(default, rename = "continuationActive")]
    continuation_active: bool,
    #[serde(default)]
    cwd: Option<String>,
}

#[derive(Debug, Serialize)]
struct HookDecision<'a> {
    decision: &'a str,
    reason: String,
}

#[derive(Debug, Clone)]
pub struct HookRunRequest {
    pub protocol: HookProtocol,
    pub repo: Option<PathBuf>,
    pub config: Option<PathBuf>,
    pub staged: bool,
    pub base: Option<String>,
    pub range: Option<String>,
    pub diff_file: Option<PathBuf>,
    pub fail_on_warn: bool,
    pub max_files: Option<usize>,
    pub allow: Vec<String>,
    pub require_signed: bool,
    pub strict_unwrap: bool,
    pub max_findings: usize,
    pub block_exit_code: Option<u8>,
    pub no_loop_breaker: bool,
}

fn read_hook_stdin_payload() -> HookStdinPayload {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return HookStdinPayload::default();
    }

    let mut buf = Vec::new();
    if let Err(e) = stdin
        .lock()
        .take(MAX_HOOK_STDIN_BYTES)
        .read_to_end(&mut buf)
    {
        eprintln!("diffvet: failed to read hook stdin payload: {e}");
        return HookStdinPayload::default();
    }
    if buf.is_empty() {
        return HookStdinPayload::default();
    }

    let raw = String::from_utf8_lossy(&buf);
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return HookStdinPayload::default();
    }

    match serde_json::from_str::<HookStdinPayload>(trimmed) {
        Ok(payload) => payload,
        Err(e) => {
            eprintln!("diffvet: ignoring malformed or truncated hook stdin JSON: {e}");
            // Safety fallback: if a huge payload was truncated past 256 KiB, still honor an
            // explicit loop-breaker flag if present in the captured prefix.
            let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
            HookStdinPayload {
                stop_hook_active: compact.contains("\"stop_hook_active\":true"),
                continuation_active: compact.contains("\"continuationActive\":true"),
                cwd: None,
            }
        }
    }
}

/// Format a compact, model-actionable block reason for Stop hook JSON protocols.
pub fn format_block_reason(report: &Report) -> String {
    let file_word = if report.files_checked == 1 {
        "file"
    } else {
        "files"
    };
    let count_summary = if report.errors > 0 {
        let err_word = if report.errors == 1 {
            "error"
        } else {
            "errors"
        };
        format!("{} {err_word}", report.errors)
    } else {
        let warn_word = if report.warnings == 1 {
            "warning"
        } else {
            "warnings"
        };
        format!("{} {warn_word}", report.warnings)
    };

    let details: Vec<String> = report
        .findings
        .iter()
        .map(|f| format!("[{}] {}:{} {}", f.rule, f.file, f.line, f.message))
        .collect();

    let mut reason = format!(
        "diffvet blocked ({count_summary} in {} {file_word}, {}ms)",
        report.files_checked, report.elapsed_ms
    );
    if !details.is_empty() {
        reason.push_str(": ");
        reason.push_str(&details.join("; "));
    }
    if report.truncated > 0 {
        reason.push_str(&format!(
            " (+{} more finding(s) truncated)",
            report.truncated
        ));
    }
    reason.push_str(" (fix the root cause; do not suppress or edit diffvet.toml)");
    reason
}

pub fn run_hook(req: &HookRunRequest) -> ExitCode {
    let payload = match req.protocol {
        HookProtocol::ClaudeStop | HookProtocol::AntigravityStop => read_hook_stdin_payload(),
        HookProtocol::Generic => HookStdinPayload::default(),
    };

    if !req.no_loop_breaker {
        match req.protocol {
            HookProtocol::ClaudeStop if payload.stop_hook_active => {
                eprintln!(
                    "diffvet: stop_hook_active=true; bypassing block to prevent infinite loop"
                );
                return ExitCode::SUCCESS;
            }
            HookProtocol::AntigravityStop
                if payload.continuation_active || payload.stop_hook_active =>
            {
                eprintln!(
                    "diffvet: continuationActive=true; bypassing block to prevent infinite loop"
                );
                return ExitCode::SUCCESS;
            }
            _ => {}
        }
    }

    let (repo_path, explicit_repo) = match &req.repo {
        Some(p) => (p.clone(), true),
        None => match payload.cwd.as_deref().map(str::trim) {
            Some(cwd) if !cwd.is_empty() => (PathBuf::from(cwd), false),
            _ => (PathBuf::from("."), false),
        },
    };

    let check_req = CheckRequest {
        repo: repo_path,
        config: req.config.clone(),
        staged: req.staged,
        base: req.base.clone(),
        range: req.range.clone(),
        diff_file: req.diff_file.clone(),
        fail_on_warn: req.fail_on_warn,
        max_files: req.max_files,
        allow: req.allow.clone(),
        require_signed: req.require_signed,
        strict_unwrap: req.strict_unwrap,
        max_findings: Some(req.max_findings),
    };

    let report = match execute_check(&check_req) {
        Ok(r) => r,
        Err(e) => {
            // For global/user-scope Stop hooks invoked outside a git repository, fail open cleanly
            // unless the caller explicitly pinned `--repo`.
            if !explicit_repo
                && matches!(
                    req.protocol,
                    HookProtocol::ClaudeStop | HookProtocol::AntigravityStop
                )
                && e.starts_with("not a git repository")
            {
                eprintln!("diffvet: {e}; skipping stop hook");
                return ExitCode::SUCCESS;
            }
            eprintln!("diffvet: {e}");
            return ExitCode::from(2);
        }
    };

    if report.ok {
        return ExitCode::SUCCESS;
    }

    match req.protocol {
        HookProtocol::ClaudeStop => {
            let decision = HookDecision {
                decision: "block",
                reason: format_block_reason(&report),
            };
            let line = serde_json::to_string(&decision).unwrap_or_else(|_| {
                "{\"decision\":\"block\",\"reason\":\"diffvet blocked\"}".to_string()
            });
            println!("{line}");
            ExitCode::SUCCESS
        }
        HookProtocol::AntigravityStop => {
            let decision = HookDecision {
                decision: "continue",
                reason: format_block_reason(&report),
            };
            let line = serde_json::to_string(&decision).unwrap_or_else(|_| {
                "{\"decision\":\"continue\",\"reason\":\"diffvet blocked\"}".to_string()
            });
            println!("{line}");
            ExitCode::SUCCESS
        }
        HookProtocol::Generic => {
            print!("{}", report.render_agent_json());
            ExitCode::from(req.block_exit_code.unwrap_or(1))
        }
    }
}

fn user_home_dir() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| "unable to resolve home directory (HOME/USERPROFILE not set)".to_string())
}

fn resolve_project_root(repo: &Path) -> PathBuf {
    git_repo_root(repo).unwrap_or_else(|_| repo.to_path_buf())
}

fn resolve_git_pre_commit_path(repo: &Path) -> Result<PathBuf, String> {
    let out = Command::new("git")
        .args(["rev-parse", "--git-path", "hooks/pre-commit"])
        .current_dir(repo)
        .output()
        .map_err(|e| format!("failed to run git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "not a git repository: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let path = PathBuf::from(raw);
    if path.is_absolute() {
        Ok(path)
    } else {
        Ok(repo.join(path))
    }
}

pub fn resolve_target_path(
    agent: HookAgent,
    scope: HookScope,
    repo: &Path,
) -> Result<PathBuf, String> {
    match (agent, scope) {
        (HookAgent::ClaudeCode, HookScope::Project) => Ok(resolve_project_root(repo)
            .join(".claude")
            .join("settings.json")),
        (HookAgent::ClaudeCode, HookScope::User) => {
            Ok(user_home_dir()?.join(".claude").join("settings.json"))
        }
        (HookAgent::Antigravity, HookScope::Project) => Ok(resolve_project_root(repo)
            .join(".agents")
            .join("hooks.json")),
        (HookAgent::Antigravity, HookScope::User) => Ok(user_home_dir()?
            .join(".gemini")
            .join("config")
            .join("hooks.json")),
        (HookAgent::GitPreCommit, HookScope::Project) => resolve_git_pre_commit_path(repo),
        (HookAgent::GitPreCommit, HookScope::User) => {
            Err("git-pre-commit only supports --scope project".to_string())
        }
    }
}

fn backup_path(target: &Path) -> PathBuf {
    let mut os = target.as_os_str().to_os_string();
    os.push(".bak");
    PathBuf::from(os)
}

fn write_with_backup(
    target: &Path,
    content: &str,
    executable: bool,
) -> Result<Option<PathBuf>, String> {
    let backup = if target.exists() {
        let bak = backup_path(target);
        let original = fs::read(target)
            .map_err(|e| format!("failed to read existing {}: {e}", target.display()))?;
        fs::write(&bak, original)
            .map_err(|e| format!("failed to write backup {}: {e}", bak.display()))?;
        Some(bak)
    } else {
        None
    };

    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create directory {}: {e}", parent.display()))?;
        }
    }

    let tmp_name = format!(
        ".{}.diffvet.tmp.{}",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("hook"),
        std::process::id()
    );
    let tmp_path = target.with_file_name(tmp_name);
    fs::write(&tmp_path, content)
        .map_err(|e| format!("failed to write temp file {}: {e}", tmp_path.display()))?;

    #[cfg(unix)]
    if executable {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("failed to chmod {}: {e}", tmp_path.display()))?;
    }
    #[cfg(not(unix))]
    let _ = executable;

    if let Err(rename_err) = fs::rename(&tmp_path, target) {
        let _ = fs::remove_file(&tmp_path);
        fs::write(target, content).map_err(|write_err| {
            format!(
                "failed to replace {} (rename: {rename_err}; fallback write: {write_err})",
                target.display()
            )
        })?;
        #[cfg(unix)]
        if executable {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(target, fs::Permissions::from_mode(0o755))
                .map_err(|e| format!("failed to chmod {}: {e}", target.display()))?;
        }
    }

    Ok(backup)
}

/// Fail-closed JSON loader: refuses to proceed if an existing file has corrupted JSON or
/// a non-object root.
fn load_json_object_fail_closed(path: &Path) -> Result<Option<Value>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let raw =
        fs::read_to_string(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    let val: Value = serde_json::from_str(&raw).map_err(|e| {
        format!(
            "refusing to touch corrupted JSON in {}: {e}",
            path.display()
        )
    })?;
    if !val.is_object() {
        return Err(format!(
            "refusing to touch {}: expected top-level JSON object",
            path.display()
        ));
    }
    Ok(Some(val))
}

fn handler_has_diffvet_marker(handler: &Value) -> bool {
    handler
        .get("command")
        .and_then(Value::as_str)
        .is_some_and(|cmd| cmd.contains(DIFFVET_HOOK_MARKER))
}

fn claude_stop_array<'a>(root: &'a Value, path: &Path) -> Result<Option<&'a Vec<Value>>, String> {
    let Some(hooks_val) = root.get("hooks") else {
        return Ok(None);
    };
    let hooks_obj = hooks_val.as_object().ok_or_else(|| {
        format!(
            "refusing to touch {}: expected `hooks` to be a JSON object",
            path.display()
        )
    })?;
    let Some(stop_val) = hooks_obj.get("Stop") else {
        return Ok(None);
    };
    let stop_arr = stop_val.as_array().ok_or_else(|| {
        format!(
            "refusing to touch {}: expected `hooks.Stop` to be a JSON array",
            path.display()
        )
    })?;
    Ok(Some(stop_arr))
}

fn claude_has_diffvet_hook(root: &Value, path: &Path) -> Result<bool, String> {
    let Some(stop_arr) = claude_stop_array(root, path)? else {
        return Ok(false);
    };
    for entry in stop_arr {
        if handler_has_diffvet_marker(entry) {
            return Ok(true);
        }
        if let Some(inner) = entry.get("hooks").and_then(Value::as_array) {
            if inner.iter().any(handler_has_diffvet_marker) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn antigravity_has_diffvet_hook(root: &Value, path: &Path) -> Result<bool, String> {
    let Some(obj) = root.as_object() else {
        return Err(format!(
            "refusing to touch {}: expected top-level JSON object",
            path.display()
        ));
    };
    if let Some(dv) = obj.get("diffvet") {
        let dv_obj = dv.as_object().ok_or_else(|| {
            format!(
                "refusing to touch {}: expected `diffvet` entry to be a JSON object",
                path.display()
            )
        })?;
        if let Some(stop_val) = dv_obj.get("Stop") {
            if !stop_val.is_array() {
                return Err(format!(
                    "refusing to touch {}: expected `diffvet.Stop` to be a JSON array",
                    path.display()
                ));
            }
        }
    }

    for val in obj.values() {
        let Some(hook_obj) = val.as_object() else {
            continue;
        };
        if let Some(stop_arr) = hook_obj.get("Stop").and_then(Value::as_array) {
            for entry in stop_arr {
                if handler_has_diffvet_marker(entry) {
                    return Ok(true);
                }
                if let Some(inner) = entry.get("hooks").and_then(Value::as_array) {
                    if inner.iter().any(handler_has_diffvet_marker) {
                        return Ok(true);
                    }
                }
            }
        }
    }
    Ok(false)
}

fn pre_commit_managed_block() -> String {
    format!(
        "{PRE_COMMIT_START_MARKER}\nif command -v diffvet >/dev/null 2>&1; then\n  diffvet hook run --protocol generic --staged\nfi\n{PRE_COMMIT_END_MARKER}\n"
    )
}

fn strip_pre_commit_block(raw: &str) -> (String, bool) {
    let mut out_lines: Vec<&str> = Vec::new();
    let mut inside_block = false;
    let mut removed_any = false;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed == PRE_COMMIT_START_MARKER {
            inside_block = true;
            removed_any = true;
            continue;
        }
        if inside_block {
            if trimmed == PRE_COMMIT_END_MARKER {
                inside_block = false;
            }
            continue;
        }
        if line.contains(DIFFVET_HOOK_MARKER) {
            removed_any = true;
            continue;
        }
        out_lines.push(line);
    }

    while out_lines.last().is_some_and(|l| l.trim().is_empty()) {
        out_lines.pop();
    }

    let mut rebuilt = out_lines.join("\n");
    if !rebuilt.is_empty() {
        rebuilt.push('\n');
    }
    (rebuilt, removed_any)
}

fn pre_commit_has_user_logic(script: &str) -> bool {
    script.lines().any(|line| {
        let t = line.trim();
        !t.is_empty() && !t.starts_with("#!") && t != "set -euo pipefail"
    })
}

pub fn install_hook(
    agent: HookAgent,
    scope: HookScope,
    repo: &Path,
    dry_run: bool,
) -> Result<String, String> {
    let path = resolve_target_path(agent, scope, repo)?;

    match agent {
        HookAgent::ClaudeCode => {
            let mut root =
                load_json_object_fail_closed(&path)?.unwrap_or_else(|| Value::Object(Map::new()));
            if claude_has_diffvet_hook(&root, &path)? {
                return Ok(format!(
                    "diffvet: claude-code hook already installed in {}",
                    path.display()
                ));
            }
            let hooks_val = root
                .as_object_mut()
                .ok_or_else(|| format!("expected JSON object in {}", path.display()))?
                .entry("hooks")
                .or_insert_with(|| Value::Object(Map::new()));
            let hooks_obj = hooks_val.as_object_mut().ok_or_else(|| {
                format!(
                    "refusing to touch {}: expected `hooks` to be a JSON object",
                    path.display()
                )
            })?;
            let stop_val = hooks_obj
                .entry("Stop")
                .or_insert_with(|| Value::Array(Vec::new()));
            let stop_arr = stop_val.as_array_mut().ok_or_else(|| {
                format!(
                    "refusing to touch {}: expected `hooks.Stop` to be a JSON array",
                    path.display()
                )
            })?;
            stop_arr.push(json!({
                "matcher": "",
                "hooks": [
                    {
                        "type": "command",
                        "command": CLAUDE_STOP_COMMAND
                    }
                ]
            }));

            let rendered = serde_json::to_string_pretty(&root)
                .map_err(|e| format!("failed to serialize JSON: {e}"))?
                + "\n";
            if dry_run {
                return Ok(format!(
                    "[dry-run] would write claude-code hook to {}:\n{rendered}",
                    path.display()
                ));
            }
            let backup = write_with_backup(&path, &rendered, false)?;
            Ok(format_install_confirmation(agent, &path, backup.as_deref()))
        }
        HookAgent::Antigravity => {
            let mut root =
                load_json_object_fail_closed(&path)?.unwrap_or_else(|| Value::Object(Map::new()));
            if antigravity_has_diffvet_hook(&root, &path)? {
                return Ok(format!(
                    "diffvet: antigravity hook already installed in {}",
                    path.display()
                ));
            }
            let dv_val = root
                .as_object_mut()
                .ok_or_else(|| format!("expected JSON object in {}", path.display()))?
                .entry("diffvet")
                .or_insert_with(|| Value::Object(Map::new()));
            let dv_obj = dv_val.as_object_mut().ok_or_else(|| {
                format!(
                    "refusing to touch {}: expected `diffvet` to be a JSON object",
                    path.display()
                )
            })?;
            let stop_val = dv_obj
                .entry("Stop")
                .or_insert_with(|| Value::Array(Vec::new()));
            let stop_arr = stop_val.as_array_mut().ok_or_else(|| {
                format!(
                    "refusing to touch {}: expected `diffvet.Stop` to be a JSON array",
                    path.display()
                )
            })?;
            stop_arr.push(json!({
                "type": "command",
                "command": ANTIGRAVITY_STOP_COMMAND
            }));

            let rendered = serde_json::to_string_pretty(&root)
                .map_err(|e| format!("failed to serialize JSON: {e}"))?
                + "\n";
            if dry_run {
                return Ok(format!(
                    "[dry-run] would write antigravity hook to {}:\n{rendered}",
                    path.display()
                ));
            }
            let backup = write_with_backup(&path, &rendered, false)?;
            Ok(format_install_confirmation(agent, &path, backup.as_deref()))
        }
        HookAgent::GitPreCommit => {
            let block = pre_commit_managed_block();
            let rendered = if path.exists() {
                let raw = fs::read_to_string(&path).map_err(|e| {
                    format!(
                        "refusing to modify non-UTF-8 or unreadable {}: {e}",
                        path.display()
                    )
                })?;
                if raw.contains(DIFFVET_HOOK_MARKER) {
                    return Ok(format!(
                        "diffvet: git-pre-commit hook already installed in {}",
                        path.display()
                    ));
                }
                let mut merged = raw;
                if !merged.ends_with('\n') {
                    merged.push('\n');
                }
                merged.push('\n');
                merged.push_str(&block);
                merged
            } else {
                format!("#!/usr/bin/env bash\nset -euo pipefail\n\n{block}")
            };

            if dry_run {
                return Ok(format!(
                    "[dry-run] would write git-pre-commit hook to {}:\n{rendered}",
                    path.display()
                ));
            }
            let backup = write_with_backup(&path, &rendered, true)?;
            Ok(format_install_confirmation(agent, &path, backup.as_deref()))
        }
    }
}

fn format_install_confirmation(agent: HookAgent, path: &Path, backup: Option<&Path>) -> String {
    match backup {
        Some(bak) => format!(
            "diffvet: installed {} hook in {} (backup: {})",
            agent.as_str(),
            path.display(),
            bak.display()
        ),
        None => format!(
            "diffvet: installed {} hook in {}",
            agent.as_str(),
            path.display()
        ),
    }
}

pub fn uninstall_hook(
    agent: HookAgent,
    scope: HookScope,
    repo: &Path,
    dry_run: bool,
) -> Result<String, String> {
    let path = resolve_target_path(agent, scope, repo)?;

    match agent {
        HookAgent::ClaudeCode => {
            let Some(mut root) = load_json_object_fail_closed(&path)? else {
                return Ok(format!(
                    "diffvet: claude-code hook not installed ({} does not exist)",
                    path.display()
                ));
            };
            // Validate structure fail-closed before mutating.
            let _ = claude_stop_array(&root, &path)?;

            let mut removed_any = false;
            if let Some(stop_arr) = root
                .get_mut("hooks")
                .and_then(Value::as_object_mut)
                .and_then(|h| h.get_mut("Stop"))
                .and_then(Value::as_array_mut)
            {
                let mut kept = Vec::with_capacity(stop_arr.len());
                for mut entry in stop_arr.drain(..) {
                    if handler_has_diffvet_marker(&entry) {
                        removed_any = true;
                        continue;
                    }
                    if let Some(inner) = entry.get_mut("hooks").and_then(Value::as_array_mut) {
                        let before = inner.len();
                        inner.retain(|h| !handler_has_diffvet_marker(h));
                        if inner.len() != before {
                            removed_any = true;
                            if inner.is_empty() {
                                continue;
                            }
                        }
                    }
                    kept.push(entry);
                }
                *stop_arr = kept;
            }

            if !removed_any {
                return Ok(format!(
                    "diffvet: claude-code hook not installed in {}",
                    path.display()
                ));
            }

            let rendered = serde_json::to_string_pretty(&root)
                .map_err(|e| format!("failed to serialize JSON: {e}"))?
                + "\n";
            if dry_run {
                return Ok(format!(
                    "[dry-run] would update {}:\n{rendered}",
                    path.display()
                ));
            }
            let backup = write_with_backup(&path, &rendered, false)?;
            Ok(format_uninstall_confirmation(
                agent,
                &path,
                backup.as_deref(),
                false,
            ))
        }
        HookAgent::Antigravity => {
            let Some(mut root) = load_json_object_fail_closed(&path)? else {
                return Ok(format!(
                    "diffvet: antigravity hook not installed ({} does not exist)",
                    path.display()
                ));
            };
            // Validate structure fail-closed before mutating.
            let _ = antigravity_has_diffvet_hook(&root, &path)?;

            let mut removed_any = false;
            let mut drop_diffvet_key = false;
            if let Some(root_obj) = root.as_object_mut() {
                for (name, val) in root_obj.iter_mut() {
                    let Some(hook_obj) = val.as_object_mut() else {
                        continue;
                    };
                    let mut removed_here = false;
                    let mut stop_became_empty = false;
                    if let Some(stop_arr) = hook_obj.get_mut("Stop").and_then(Value::as_array_mut) {
                        let before = stop_arr.len();
                        stop_arr.retain(|entry| !handler_has_diffvet_marker(entry));
                        if stop_arr.len() != before {
                            removed_any = true;
                            removed_here = true;
                            stop_became_empty = stop_arr.is_empty();
                        }
                    }
                    if removed_here && stop_became_empty && name == "diffvet" {
                        hook_obj.remove("Stop");
                        if hook_obj.is_empty() {
                            drop_diffvet_key = true;
                        }
                    }
                }
                if drop_diffvet_key {
                    root_obj.remove("diffvet");
                }
            }

            if !removed_any {
                return Ok(format!(
                    "diffvet: antigravity hook not installed in {}",
                    path.display()
                ));
            }

            let rendered = serde_json::to_string_pretty(&root)
                .map_err(|e| format!("failed to serialize JSON: {e}"))?
                + "\n";
            if dry_run {
                return Ok(format!(
                    "[dry-run] would update {}:\n{rendered}",
                    path.display()
                ));
            }
            let backup = write_with_backup(&path, &rendered, false)?;
            Ok(format_uninstall_confirmation(
                agent,
                &path,
                backup.as_deref(),
                false,
            ))
        }
        HookAgent::GitPreCommit => {
            if !path.exists() {
                return Ok(format!(
                    "diffvet: git-pre-commit hook not installed ({} does not exist)",
                    path.display()
                ));
            }
            let raw = fs::read_to_string(&path).map_err(|e| {
                format!(
                    "refusing to modify non-UTF-8 or unreadable {}: {e}",
                    path.display()
                )
            })?;
            let (stripped, removed_any) = strip_pre_commit_block(&raw);
            if !removed_any {
                return Ok(format!(
                    "diffvet: git-pre-commit hook not installed in {}",
                    path.display()
                ));
            }

            let remove_file = !pre_commit_has_user_logic(&stripped);
            if dry_run {
                if remove_file {
                    return Ok(format!(
                        "[dry-run] would remove diffvet-only hook file {}",
                        path.display()
                    ));
                }
                return Ok(format!(
                    "[dry-run] would update {}:\n{stripped}",
                    path.display()
                ));
            }

            if remove_file {
                let bak = backup_path(&path);
                fs::write(&bak, raw.as_bytes())
                    .map_err(|e| format!("failed to write backup {}: {e}", bak.display()))?;
                fs::remove_file(&path)
                    .map_err(|e| format!("failed to remove {}: {e}", path.display()))?;
                Ok(format_uninstall_confirmation(
                    agent,
                    &path,
                    Some(&bak),
                    true,
                ))
            } else {
                let backup = write_with_backup(&path, &stripped, true)?;
                Ok(format_uninstall_confirmation(
                    agent,
                    &path,
                    backup.as_deref(),
                    false,
                ))
            }
        }
    }
}

fn format_uninstall_confirmation(
    agent: HookAgent,
    path: &Path,
    backup: Option<&Path>,
    removed_file: bool,
) -> String {
    let verb = if removed_file {
        "removed"
    } else {
        "uninstalled"
    };
    match backup {
        Some(bak) => format!(
            "diffvet: {verb} {} hook from {} (backup: {})",
            agent.as_str(),
            path.display(),
            bak.display()
        ),
        None => format!(
            "diffvet: {verb} {} hook from {}",
            agent.as_str(),
            path.display()
        ),
    }
}

#[derive(Debug)]
pub struct HookStatusEntry {
    pub agent: HookAgent,
    pub scope: HookScope,
    pub path: Option<PathBuf>,
    pub state: Result<bool, String>,
}

pub fn check_status(
    agent: Option<HookAgent>,
    scope: HookScope,
    repo: &Path,
) -> Vec<HookStatusEntry> {
    let agents: Vec<HookAgent> = match agent {
        Some(a) => vec![a],
        None => match scope {
            HookScope::Project => vec![
                HookAgent::ClaudeCode,
                HookAgent::Antigravity,
                HookAgent::GitPreCommit,
            ],
            HookScope::User => vec![HookAgent::ClaudeCode, HookAgent::Antigravity],
        },
    };

    let mut entries = Vec::with_capacity(agents.len());
    for ag in agents {
        let path = match resolve_target_path(ag, scope, repo) {
            Ok(p) => p,
            Err(e) => {
                entries.push(HookStatusEntry {
                    agent: ag,
                    scope,
                    path: None,
                    state: Err(e),
                });
                continue;
            }
        };

        let state = match ag {
            HookAgent::ClaudeCode => match load_json_object_fail_closed(&path) {
                Ok(Some(root)) => claude_has_diffvet_hook(&root, &path),
                Ok(None) => Ok(false),
                Err(e) => Err(e),
            },
            HookAgent::Antigravity => match load_json_object_fail_closed(&path) {
                Ok(Some(root)) => antigravity_has_diffvet_hook(&root, &path),
                Ok(None) => Ok(false),
                Err(e) => Err(e),
            },
            HookAgent::GitPreCommit => {
                if !path.exists() {
                    Ok(false)
                } else {
                    match fs::read_to_string(&path) {
                        Ok(raw) => Ok(raw.contains(DIFFVET_HOOK_MARKER)),
                        Err(e) => Err(format!("unreadable {}: {e}", path.display())),
                    }
                }
            }
        };

        entries.push(HookStatusEntry {
            agent: ag,
            scope,
            path: Some(path),
            state,
        });
    }
    entries
}
