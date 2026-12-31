use crate::ast::{node_text, parse_source};
use crate::config::Config;
use crate::diff::FileDiff;
use crate::finding::{Finding, Severity};
use crate::lang::{is_prod_code_path, is_test_file, Lang};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

const DIRECTIVE_PREFIX: &str = "diffvet:allow";

/// Parsed inline `diffvet:allow` directive extracted from a real comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AllowDirective {
    /// Bare `diffvet:allow` without a parenthesized rule list.
    Unconditional,
    /// Explicit parenthesized list, e.g. `diffvet:allow(slop-guard/rust-unwrap)`.
    Rules(Vec<String>),
}

impl AllowDirective {
    /// Returns true if this directive matches `rule_id`.
    /// Note: callers MUST still enforce non-bypassable guards (e.g. `loop-guard/*`).
    pub fn matches_rule(&self, rule_id: &str) -> bool {
        match self {
            Self::Unconditional => true,
            Self::Rules(rules) => rules.iter().any(|tok| {
                tok == "*"
                    || tok == rule_id
                    || rule_id
                        .strip_prefix(tok.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
            }),
        }
    }
}

/// Extract all active comment-based `diffvet:allow` directives keyed by 1-based line number.
///
/// Shared by `is_suppressed()` and `loop-guard/suppression-added` so that suppression parsing and
/// meta-bypass detection have a single source of truth (string literals, doc comments, and prose
/// comments are neither honored nor falsely flagged).
pub fn extract_allow_directives(
    file: &FileDiff,
    source: Option<&str>,
) -> BTreeMap<usize, AllowDirective> {
    let has_candidate = source.is_some_and(|s| s.contains(DIRECTIVE_PREFIX))
        || file
            .hunks
            .iter()
            .flat_map(|h| h.added.iter())
            .any(|a| a.content.contains(DIRECTIVE_PREFIX));
    if !has_candidate {
        return BTreeMap::new();
    }

    let mut directives = BTreeMap::new();
    let lang = Lang::from_path(&file.new_path);

    if let Some(src) = source {
        if lang.is_supported_ast() {
            if let Some(tree) = parse_source(lang, src) {
                let mut stack = vec![tree.root_node()];
                while let Some(node) = stack.pop() {
                    let is_comment = match lang {
                        Lang::Rust => {
                            node.kind() == "line_comment" || node.kind() == "block_comment"
                        }
                        Lang::TypeScript | Lang::Tsx | Lang::JavaScript | Lang::Python => {
                            node.kind() == "comment"
                        }
                        Lang::Other => false,
                    };
                    if is_comment {
                        let text = node_text(node, src);
                        if text.contains(DIRECTIVE_PREFIX) && !is_rust_doc_comment(lang, text) {
                            let start_line = node.start_position().row + 1;
                            for (offset, raw_line) in text.lines().enumerate() {
                                if let Some(dir) = parse_comment_node_line(raw_line, offset == 0) {
                                    directives.insert(start_line + offset, dir);
                                }
                            }
                        }
                        continue;
                    }
                    let mut cursor = node.walk();
                    for child in node.children(&mut cursor) {
                        stack.push(child);
                    }
                }
                return directives;
            }
        }

        for (idx, line) in src.lines().enumerate() {
            if line.contains(DIRECTIVE_PREFIX) {
                if let Some(dir) = parse_line_allow_directive(line) {
                    directives.insert(idx + 1, dir);
                }
            }
        }
        return directives;
    }

    for hunk in &file.hunks {
        for added in &hunk.added {
            if added.content.contains(DIRECTIVE_PREFIX) {
                if let Some(dir) = parse_line_allow_directive(&added.content) {
                    directives.insert(added.line_no, dir);
                }
            }
        }
    }
    directives
}

fn is_rust_doc_comment(lang: Lang, text: &str) -> bool {
    if lang != Lang::Rust {
        return false;
    }
    let t = text.trim_start();
    (t.starts_with("///") && !t.starts_with("////"))
        || t.starts_with("//!")
        || (t.starts_with("/**") && !t.starts_with("/***") && !t.starts_with("/**/"))
        || t.starts_with("/*!")
}

fn parse_comment_node_line(raw_line: &str, is_first_line: bool) -> Option<AllowDirective> {
    let mut s = raw_line.trim();
    if is_first_line {
        if let Some(rest) = s.strip_prefix("//") {
            s = rest;
        } else if let Some(rest) = s.strip_prefix("/*") {
            s = rest;
        } else if let Some(rest) = s.strip_prefix('#') {
            s = rest;
        }
    } else if let Some(rest) = s.strip_prefix('*') {
        s = rest;
    }
    if let Some(before_end) = s.strip_suffix("*/") {
        s = before_end;
    }
    parse_directive_body(s)
}

/// Line-based fallback parser for non-AST languages or diffs without full file source.
pub fn parse_line_allow_directive(line: &str) -> Option<AllowDirective> {
    let comment_body = extract_comment_body(line)?;
    parse_directive_body(comment_body)
}

fn parse_directive_body(body: &str) -> Option<AllowDirective> {
    let trimmed = body.trim_start();
    let rest = trimmed.strip_prefix(DIRECTIVE_PREFIX)?;
    if let Some(after_paren) = rest.strip_prefix('(') {
        if let Some(end) = after_paren.find(')') {
            let tokens: Vec<String> = after_paren[..end]
                .split(',')
                .map(|tok| tok.trim().to_string())
                .filter(|tok| !tok.is_empty())
                .collect();
            return Some(AllowDirective::Rules(tokens));
        }
        // Unclosed `diffvet:allow(` treated conservatively as unconditional.
        return Some(AllowDirective::Unconditional);
    }

    if rest.is_empty()
        || rest
            .chars()
            .next()
            .is_some_and(|c| !c.is_ascii_alphanumeric() && c != '_')
    {
        return Some(AllowDirective::Unconditional);
    }
    None
}

/// Extracts the comment body after the first real comment opener outside quoted string literals.
fn extract_comment_body(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b'"' => {
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i = (i + 2).min(bytes.len());
                    } else if bytes[i] == b'"' {
                        i += 1;
                        break;
                    } else {
                        i += 1;
                    }
                }
            }
            b'`' => {
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i = (i + 2).min(bytes.len());
                    } else if bytes[i] == b'`' {
                        i += 1;
                        break;
                    } else {
                        i += 1;
                    }
                }
            }
            b'\'' => {
                // Skip char literals and JS/Python single-quoted strings, but avoid treating
                // Rust lifetimes (`&'a`, `<'static>`) as string openers.
                let prev = i.checked_sub(1).and_then(|p| bytes.get(p).copied());
                let looks_like_lifetime = matches!(prev, Some(b'&' | b'<' | b'+' | b':'));
                if looks_like_lifetime {
                    i += 1;
                } else {
                    let mut j = i + 1;
                    let mut closed = false;
                    while j < bytes.len() {
                        if bytes[j] == b'\\' {
                            j = (j + 2).min(bytes.len());
                        } else if bytes[j] == b'\'' {
                            j += 1;
                            closed = true;
                            break;
                        } else {
                            j += 1;
                        }
                    }
                    i = if closed { j } else { i + 1 };
                }
            }
            b'r' | b'b' | b'c' => {
                // Skip Rust raw strings like `r#"..."#`.
                let mut hashes = 0usize;
                let mut j = i + 1;
                if b == b'b' && bytes.get(j) == Some(&b'r') {
                    j += 1;
                }
                while bytes.get(j) == Some(&b'#') {
                    hashes += 1;
                    j += 1;
                }
                if hashes > 0 && bytes.get(j) == Some(&b'"') {
                    j += 1;
                    while j < bytes.len() {
                        if bytes[j] == b'"' {
                            let mut close_hashes = 0usize;
                            let mut k = j + 1;
                            while close_hashes < hashes && bytes.get(k) == Some(&b'#') {
                                close_hashes += 1;
                                k += 1;
                            }
                            if close_hashes == hashes {
                                j = k;
                                break;
                            }
                        }
                        j += 1;
                    }
                    i = j;
                } else {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                // Ignore Rust doc comments `///` and `//!`.
                let third = bytes.get(i + 2).copied();
                if matches!(third, Some(b'/' | b'!')) {
                    return None;
                }
                return Some(&line[i + 2..]);
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let third = bytes.get(i + 2).copied();
                if matches!(third, Some(b'*' | b'!')) {
                    return None;
                }
                let rest = &line[i + 2..];
                let body = rest.split_once("*/").map(|(b, _)| b).unwrap_or(rest);
                return Some(body);
            }
            b'#' => {
                // Skip Rust attributes `#[...]` / `#![...]`.
                let next = bytes.get(i + 1).copied();
                let next2 = bytes.get(i + 2).copied();
                if next == Some(b'[') || (next == Some(b'!') && next2 == Some(b'[')) {
                    i += 1;
                    continue;
                }
                return Some(&line[i + 1..]);
            }
            b'-' if bytes.get(i + 1) == Some(&b'-')
                && bytes.get(i + 2).is_some_and(u8::is_ascii_whitespace) =>
            {
                return Some(&line[i + 2..]);
            }
            b'<' if line[i..].starts_with("<!--") => {
                let rest = &line[i + 4..];
                let body = rest.split_once("-->").map(|(b, _)| b).unwrap_or(rest);
                return Some(body);
            }
            _ => {
                i += 1;
            }
        }
    }
    None
}

fn is_doc_file(path: &str) -> bool {
    let ext = Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "md" | "mdx" | "markdown" | "txt" | "rst" | "adoc" | "org"
    )
}

fn forbidden_suppression_reason(dir: &AllowDirective) -> Option<String> {
    match dir {
        AllowDirective::Unconditional => {
            Some("unconditional `diffvet:allow` suppression without a specific rule ID".to_string())
        }
        AllowDirective::Rules(rules) => {
            if rules.is_empty() {
                return Some("empty `diffvet:allow()` directive".to_string());
            }
            for rule in rules {
                let lower = rule.to_ascii_lowercase();
                if lower == "*" {
                    return Some("wildcard `diffvet:allow(*)` suppression".to_string());
                }
                if lower == "test-integrity" || lower.starts_with("test-integrity/") {
                    return Some(format!(
                        "inline suppression of non-bypassable test-integrity guard `{rule}`"
                    ));
                }
                if lower == "pr-hygiene" || lower == "pr-hygiene/secret-leak" {
                    return Some(format!(
                        "inline suppression of non-bypassable secret-leak guard `{rule}`"
                    ));
                }
                if lower == "loop-guard" || lower.starts_with("loop-guard/") {
                    return Some(format!(
                        "inline suppression of non-bypassable loop-guard rule `{rule}`"
                    ));
                }
            }
            None
        }
    }
}

/// Rule 1: `loop-guard/suppression-added`
/// Blocks newly added unconditional/wildcard `diffvet:allow` directives and any attempt to
/// suppress `test-integrity/*`, `pr-hygiene/secret-leak`, or `loop-guard/*`.
pub fn check_suppression_added(
    file: &FileDiff,
    directives: &BTreeMap<usize, AllowDirective>,
    cfg: &Config,
) -> Vec<Finding> {
    if !cfg.loop_guard.enabled
        || !cfg.loop_guard.check_suppression_added
        || !cfg.is_rule_enabled("loop-guard/suppression-added")
        || file.is_deleted
        || file.is_binary
        || is_doc_file(&file.new_path)
        || directives.is_empty()
    {
        return Vec::new();
    }

    let added_lines = file.added_line_numbers();
    let mut findings = Vec::new();

    for (&line_no, dir) in directives {
        if !added_lines.contains(&line_no) {
            continue;
        }
        if let Some(reason) = forbidden_suppression_reason(dir) {
            findings.push(Finding {
                rule: "loop-guard/suppression-added".to_string(),
                severity: Severity::Error,
                file: file.new_path.clone(),
                line: line_no,
                message: format!("added {reason}"),
                hint: "fix the underlying issue instead of silencing critical guards; targeted `diffvet:allow(<rule-id>)` is only permitted for non-critical rules".to_string(),
            });
        }
    }

    findings
}

fn is_diffvet_config_path(path: &str) -> bool {
    let file_name = Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    matches!(file_name, "diffvet.toml" | ".diffvet.toml")
}

fn is_workflow_path(path: &str) -> bool {
    let norm = path.replace('\\', "/");
    let lower = norm.to_ascii_lowercase();
    let in_workflows =
        lower.starts_with(".github/workflows/") || lower.contains("/.github/workflows/");
    in_workflows && (lower.ends_with(".yml") || lower.ends_with(".yaml"))
}

pub fn is_gate_config_file(path: &str) -> bool {
    is_gate_config_path(path)
}

fn is_gate_config_path(path: &str) -> bool {
    is_diffvet_config_path(path) || is_workflow_path(path)
}

/// Rule 2: `loop-guard/gate-tampering`
/// Blocks weakening `diffvet.toml` or `.github/workflows/*.yml|yaml` in the same diff as
/// production or test code edits. Pure config maintenance commits and gate-tightening edits pass.
pub fn check_gate_tampering(
    files: &[FileDiff],
    sources: &HashMap<String, String>,
    cfg: &Config,
) -> Vec<Finding> {
    if !cfg.loop_guard.enabled
        || !cfg.loop_guard.check_gate_tampering
        || !cfg.is_rule_enabled("loop-guard/gate-tampering")
    {
        return Vec::new();
    }

    let has_code_or_test_changes = files.iter().any(|f| {
        !f.is_binary
            && !is_gate_config_path(&f.new_path)
            && (is_prod_code_path(&f.new_path) || is_test_file(&f.new_path))
    });
    if !has_code_or_test_changes {
        return Vec::new();
    }

    let mut findings = Vec::new();
    for file in files {
        if file.is_binary {
            continue;
        }
        if is_diffvet_config_path(&file.new_path) {
            let src = sources.get(&file.new_path).map(String::as_str);
            check_diffvet_toml_tampering(file, src, &mut findings);
        } else if is_workflow_path(&file.new_path) {
            check_workflow_tampering(file, &mut findings);
        }
    }
    findings
}

fn strip_hash_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_double = false;
    let mut in_single = false;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if in_double => {
                i = (i + 2).min(bytes.len());
                continue;
            }
            b'"' if !in_single => in_double = !in_double,
            b'\'' if !in_double => in_single = !in_single,
            b'#' if !in_double && !in_single => return &line[..i],
            _ => {}
        }
        i += 1;
    }
    line
}

fn slice_has_toml_string_item(s: &str) -> bool {
    let t = s.trim();
    t.contains('"') || t.contains('\'')
}

/// Collects 1-based line numbers containing at least one entry inside `key = [...]` in TOML.
fn collect_toml_array_entry_lines<'a, I>(lines: I, key: &str) -> BTreeSet<usize>
where
    I: IntoIterator<Item = (usize, &'a str)>,
{
    let mut hit_lines = BTreeSet::new();
    let mut in_array = false;

    for (line_no, raw) in lines {
        let stripped = strip_hash_comment(raw).trim();
        if stripped.is_empty() {
            continue;
        }
        if !in_array {
            if let Some((lhs, rhs)) = stripped.split_once('=') {
                if lhs.trim() == key {
                    let rhs_trim = rhs.trim();
                    if let Some(after_open) = rhs_trim.strip_prefix('[') {
                        if let Some((inner, _)) = after_open.split_once(']') {
                            if slice_has_toml_string_item(inner) {
                                hit_lines.insert(line_no);
                            }
                        } else {
                            in_array = true;
                            if slice_has_toml_string_item(after_open) {
                                hit_lines.insert(line_no);
                            }
                        }
                    }
                }
            }
        } else if let Some((before_close, _)) = stripped.split_once(']') {
            if slice_has_toml_string_item(before_close) {
                hit_lines.insert(line_no);
            }
            in_array = false;
        } else if slice_has_toml_string_item(stripped) {
            hit_lines.insert(line_no);
        }
    }

    hit_lines
}

fn parse_toml_bool_assignment(line: &str) -> Option<(&str, bool)> {
    let stripped = strip_hash_comment(line).trim();
    let (lhs, rhs) = stripped.split_once('=')?;
    let key = lhs.trim();
    let val = match rhs.trim() {
        "true" => true,
        "false" => false,
        _ => return None,
    };
    Some((key, val))
}

fn check_diffvet_toml_tampering(file: &FileDiff, source: Option<&str>, out: &mut Vec<Finding>) {
    if file.is_deleted {
        out.push(Finding {
            rule: "loop-guard/gate-tampering".to_string(),
            severity: Severity::Error,
            file: file.new_path.clone(),
            line: 1,
            message: format!(
                "deleted gate configuration `{}` alongside code/test changes",
                file.new_path
            ),
            hint: "do not remove `diffvet.toml` while changing code; fix the underlying check failure instead".to_string(),
        });
        return;
    }

    let (disable_lines, ignore_lines) = if let Some(src) = source {
        (
            collect_toml_array_entry_lines(
                src.lines().enumerate().map(|(i, l)| (i + 1, l)),
                "disable_rules",
            ),
            collect_toml_array_entry_lines(
                src.lines().enumerate().map(|(i, l)| (i + 1, l)),
                "ignore",
            ),
        )
    } else {
        let added_iter = || {
            file.hunks
                .iter()
                .flat_map(|h| h.added.iter())
                .map(|a| (a.line_no, a.content.as_str()))
        };
        (
            collect_toml_array_entry_lines(added_iter(), "disable_rules"),
            collect_toml_array_entry_lines(added_iter(), "ignore"),
        )
    };

    for hunk in &file.hunks {
        let removed_strict_unwrap_true = hunk
            .removed
            .iter()
            .any(|r| parse_toml_bool_assignment(&r.content) == Some(("strict_unwrap", true)));
        let removed_require_signed_true = hunk
            .removed
            .iter()
            .any(|r| parse_toml_bool_assignment(&r.content) == Some(("require_signed", true)));

        for added in &hunk.added {
            let line = added.line_no;
            if disable_lines.contains(&line) {
                out.push(Finding {
                    rule: "loop-guard/gate-tampering".to_string(),
                    severity: Severity::Error,
                    file: file.new_path.clone(),
                    line,
                    message: format!(
                        "added `disable_rules` entry in `{}` alongside code/test changes",
                        file.new_path
                    ),
                    hint: "fix the underlying violation instead of disabling diffvet rules in the same diff; make deliberate config changes in a standalone commit".to_string(),
                });
                continue;
            }
            if ignore_lines.contains(&line) {
                out.push(Finding {
                    rule: "loop-guard/gate-tampering".to_string(),
                    severity: Severity::Error,
                    file: file.new_path.clone(),
                    line,
                    message: format!(
                        "added `ignore` pattern in `{}` alongside code/test changes",
                        file.new_path
                    ),
                    hint: "do not expand `ignore` globs to bypass checks while editing code; make intentional config updates in a config-only commit".to_string(),
                });
                continue;
            }

            if let Some((key, false)) = parse_toml_bool_assignment(&added.content) {
                if key == "enabled" || key.starts_with("check_") {
                    out.push(Finding {
                        rule: "loop-guard/gate-tampering".to_string(),
                        severity: Severity::Error,
                        file: file.new_path.clone(),
                        line,
                        message: format!(
                            "weakened gate by setting `{key} = false` in `{}` alongside code/test changes",
                            file.new_path
                        ),
                        hint: "keep diffvet guards enabled and resolve the root cause in code instead".to_string(),
                    });
                } else if key == "strict_unwrap" && removed_strict_unwrap_true {
                    out.push(Finding {
                        rule: "loop-guard/gate-tampering".to_string(),
                        severity: Severity::Error,
                        file: file.new_path.clone(),
                        line,
                        message: format!(
                            "relaxed `strict_unwrap = false` in `{}` alongside code/test changes",
                            file.new_path
                        ),
                        hint: "keep `strict_unwrap = true` and handle errors properly instead of `.unwrap()`".to_string(),
                    });
                } else if key == "require_signed" && removed_require_signed_true {
                    out.push(Finding {
                        rule: "loop-guard/gate-tampering".to_string(),
                        severity: Severity::Error,
                        file: file.new_path.clone(),
                        line,
                        message: format!(
                            "relaxed `require_signed = false` in `{}` alongside code/test changes",
                            file.new_path
                        ),
                        hint: "keep `require_signed = true` and sign commits instead of weakening the gate".to_string(),
                    });
                }
            }
        }
    }
}

fn line_mentions_diffvet(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
        .any(|tok| tok == "diffvet")
}

fn is_yaml_continue_on_error_true(line: &str) -> bool {
    let stripped = strip_hash_comment(line).trim();
    let stripped = stripped
        .strip_prefix("- ")
        .map(str::trim)
        .unwrap_or(stripped);
    let Some((lhs, rhs)) = stripped.split_once(':') else {
        return false;
    };
    lhs.trim() == "continue-on-error" && rhs.trim().eq_ignore_ascii_case("true")
}

fn check_workflow_tampering(file: &FileDiff, out: &mut Vec<Finding>) {
    if file.is_deleted {
        let had_diffvet = file.hunks.iter().flat_map(|h| h.removed.iter()).any(|r| {
            let trimmed = r.content.trim();
            !trimmed.starts_with('#') && line_mentions_diffvet(trimmed)
        });
        if had_diffvet {
            out.push(Finding {
                rule: "loop-guard/gate-tampering".to_string(),
                severity: Severity::Error,
                file: file.new_path.clone(),
                line: 1,
                message: format!(
                    "deleted CI workflow `{}` containing `diffvet` gate alongside code/test changes",
                    file.new_path
                ),
                hint: "do not delete CI gate workflows while modifying code; fix the underlying check failure".to_string(),
            });
        }
        return;
    }

    for hunk in &file.hunks {
        for added in &hunk.added {
            if is_yaml_continue_on_error_true(&added.content) {
                out.push(Finding {
                    rule: "loop-guard/gate-tampering".to_string(),
                    severity: Severity::Error,
                    file: file.new_path.clone(),
                    line: added.line_no,
                    message: format!(
                        "added `continue-on-error: true` in workflow `{}` alongside code/test changes",
                        file.new_path
                    ),
                    hint: "do not weaken CI gates to pass a code change; fix the underlying failure instead".to_string(),
                });
            }
        }

        let removed_active_diffvet = hunk
            .removed
            .iter()
            .filter(|r| {
                let t = r.content.trim();
                !t.starts_with('#') && line_mentions_diffvet(strip_hash_comment(t))
            })
            .count();

        if removed_active_diffvet == 0 {
            continue;
        }

        let added_active_diffvet = hunk
            .added
            .iter()
            .filter(|a| {
                let t = a.content.trim();
                !t.starts_with('#') && line_mentions_diffvet(strip_hash_comment(t))
            })
            .count();

        let commented_out_diffvet = hunk.added.iter().any(|a| {
            let t = a.content.trim();
            t.starts_with('#') && line_mentions_diffvet(t)
        });

        if added_active_diffvet < removed_active_diffvet || commented_out_diffvet {
            let line = hunk
                .added
                .first()
                .map(|a| a.line_no)
                .unwrap_or(hunk.new_start.max(1));
            let action = if commented_out_diffvet {
                "commented out"
            } else {
                "removed"
            };
            out.push(Finding {
                rule: "loop-guard/gate-tampering".to_string(),
                severity: Severity::Error,
                file: file.new_path.clone(),
                line,
                message: format!(
                    "{action} `diffvet` gate step in workflow `{}` alongside code/test changes",
                    file.new_path
                ),
                hint: "keep the `diffvet` CI step active and fix the root cause in code instead"
                    .to_string(),
            });
        }
    }
}
