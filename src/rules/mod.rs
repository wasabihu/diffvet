pub mod arch;
pub mod hygiene;
pub mod scope;

use crate::ast;
use crate::config::Config;
use crate::diff::{
    check_unsigned_commits, collect_git_diff, parse_unified_diff, read_target_files, DiffTarget,
    FileDiff,
};
use crate::finding::{Finding, Report, Severity};
use globset::{Glob, GlobSet, GlobSetBuilder};
use std::collections::HashMap;
use std::path::Path;
use std::time::Instant;

fn build_ignore_set(patterns: &[String]) -> GlobSet {
    let mut builder = GlobSetBuilder::new();
    for pat in patterns {
        if let Ok(g) = Glob::new(pat) {
            builder.add(g);
        }
    }
    builder.build().unwrap_or_else(|_| GlobSet::empty())
}

/// Checks if a finding at 1-based `line` is explicitly suppressed via `diffvet:allow`
/// on the same line or immediately preceding line.
fn is_suppressed(
    finding: &Finding,
    source: Option<&str>,
    added_map: &std::collections::BTreeMap<usize, &str>,
) -> bool {
    let check_text = |line_text: &str| -> bool {
        let Some(pos) = line_text.find("diffvet:allow") else {
            return false;
        };
        let rest = &line_text[pos + "diffvet:allow".len()..];
        if let Some(after_paren) = rest.strip_prefix('(') {
            if let Some(end) = after_paren.find(')') {
                let inner = &after_paren[..end];
                return inner.split(',').any(|tok| {
                    let t = tok.trim();
                    t == "*" || t == finding.rule || finding.rule.starts_with(&format!("{t}/"))
                });
            }
        }
        true
    };

    if let Some(src) = source {
        let lines: Vec<&str> = src.lines().collect();
        if finding.line >= 1 && finding.line <= lines.len() {
            if check_text(lines[finding.line - 1]) {
                return true;
            }
            if finding.line >= 2 && check_text(lines[finding.line - 2]) {
                return true;
            }
        }
    }

    if let Some(cur) = added_map.get(&finding.line) {
        if check_text(cur) {
            return true;
        }
    }
    if finding.line >= 2 {
        if let Some(prev) = added_map.get(&(finding.line - 1)) {
            if check_text(prev) {
                return true;
            }
        }
    }
    false
}

/// Pure in-memory entrypoint (fast unit testing + library embedding).
pub fn vet_diffs(
    all_files: &[FileDiff],
    sources: &HashMap<String, String>,
    cfg: &Config,
    fail_on_warn: bool,
) -> Report {
    let started = Instant::now();
    let ignore_set = build_ignore_set(&cfg.ignore);
    let files: Vec<FileDiff> = all_files
        .iter()
        .filter(|f| !ignore_set.is_match(&f.new_path))
        .cloned()
        .collect();

    let mut findings: Vec<Finding> = Vec::new();
    let mut total_added = 0usize;
    let mut added_maps: HashMap<&str, std::collections::BTreeMap<usize, &str>> =
        HashMap::with_capacity(files.len());

    for file in &files {
        total_added += file.added_count();
        let src = sources.get(&file.new_path).map(String::as_str);
        let added_map = file.added_lines_map();

        let mut file_findings = Vec::new();
        file_findings.extend(hygiene::check_file(file, cfg));
        if let Some(s) = src {
            file_findings.extend(ast::test_integrity::check(file, s, cfg));
            file_findings.extend(ast::slop::check(file, s, cfg));
        }

        for f in file_findings {
            if !is_suppressed(&f, src, &added_map) {
                findings.push(f);
            }
        }
        added_maps.insert(file.new_path.as_str(), added_map);
    }

    let empty_added_map = std::collections::BTreeMap::new();
    for f in ast::test_integrity::check_cross_file(&files, sources, cfg) {
        let src = sources.get(&f.file).map(String::as_str);
        let added_map = added_maps.get(f.file.as_str()).unwrap_or(&empty_added_map);
        if !is_suppressed(&f, src, added_map) {
            findings.push(f);
        }
    }

    findings.extend(hygiene::check_lockfiles(&files, cfg));
    findings.extend(arch::check(&files, sources, cfg));
    findings.extend(scope::check(&files, cfg));

    Report::from_findings(
        files.len(),
        total_added,
        started.elapsed().as_millis() as u64,
        findings,
        fail_on_warn,
    )
}

/// Full git-backed repository vetting entrypoint.
pub fn vet_repo(
    repo_root: &Path,
    target: &DiffTarget,
    cfg: &Config,
    fail_on_warn: bool,
) -> Result<Report, String> {
    let started = Instant::now();
    let raw_diff = collect_git_diff(repo_root, target)?;
    let parsed = parse_unified_diff(&raw_diff);

    let ignore_set = build_ignore_set(&cfg.ignore);
    let paths_to_read: Vec<String> = parsed
        .iter()
        .filter(|f| !f.is_deleted && !f.is_binary && !ignore_set.is_match(&f.new_path))
        .map(|f| f.new_path.clone())
        .collect();
    let sources = read_target_files(repo_root, target, &paths_to_read);

    let mut report = vet_diffs(&parsed, &sources, cfg, fail_on_warn);

    if cfg.pr_hygiene.enabled
        && cfg.pr_hygiene.require_signed
        && cfg.is_rule_enabled("pr-hygiene/unsigned-commit")
    {
        let unsigned = check_unsigned_commits(repo_root, target)?;
        if !unsigned.is_empty() {
            let mut all_findings = report.findings;
            all_findings.push(Finding {
                rule: "pr-hygiene/unsigned-commit".to_string(),
                severity: Severity::Error,
                file: ".git".to_string(),
                line: 1,
                message: format!(
                    "{} unsigned commit(s) found: {}",
                    unsigned.len(),
                    unsigned
                        .iter()
                        .take(3)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                hint: "sign commits with `git commit -S` before pushing external PRs".to_string(),
            });
            report = Report::from_findings(
                report.files_checked,
                report.added_lines,
                started.elapsed().as_millis() as u64,
                all_findings,
                fail_on_warn,
            );
        } else {
            report.elapsed_ms = started.elapsed().as_millis() as u64;
        }
    } else {
        report.elapsed_ms = started.elapsed().as_millis() as u64;
    }

    Ok(report)
}

pub const RULE_CATALOG: &[(&str, &str, &str)] = &[
    (
        "test-integrity/deleted-assertion",
        "error",
        "Removed or commented out test assertion(s) without replacing them",
    ),
    (
        "test-integrity/skipped-test",
        "error",
        "Added #[ignore], it.skip/xit, or @pytest.mark.skip/@unittest.skip",
    ),
    (
        "test-integrity/assertionless-test",
        "error",
        "Added a new test function with zero assertions",
    ),
    (
        "test-integrity/mutated-assertion",
        "warn",
        "Rewrote existing test assertion(s) in the same diff as production code",
    ),
    (
        "test-integrity/deleted-test",
        "warn",
        "Deleted existing test function or test file in the same diff as production code",
    ),
    (
        "slop-guard/empty-catch",
        "error",
        "Added empty JS/TS `catch {}` block silently swallowing errors",
    ),
    (
        "slop-guard/empty-except",
        "error",
        "Added Python `except` block containing only `pass` or `...`",
    ),
    (
        "slop-guard/bare-except",
        "error",
        "Added Python bare `except:` catching BaseException",
    ),
    (
        "slop-guard/rust-debug-or-todo",
        "error",
        "Added `todo!()`, `unimplemented!()`, or `dbg!()` in production Rust code",
    ),
    (
        "slop-guard/rust-unwrap",
        "warn",
        "Added `.unwrap()` in production Rust code (outside `#[cfg(test)]`)",
    ),
    (
        "slop-guard/ts-as-any",
        "error",
        "Added `as any` type bypass in production TypeScript",
    ),
    (
        "slop-guard/ts-ignore",
        "error",
        "Added `@ts-ignore` or `@ts-nocheck` directive in production TypeScript",
    ),
    (
        "slop-guard/debugger",
        "error",
        "Added `debugger;`, `breakpoint()`, or `pdb.set_trace()`",
    ),
    (
        "pr-hygiene/abs-path",
        "error",
        "Added hardcoded local home path (`/Users/<you>/...`, `/home/<you>/...`, `C:\\Users\\...`)",
    ),
    (
        "pr-hygiene/secret-leak",
        "error",
        "Added high-confidence API key, token, or private key header",
    ),
    (
        "pr-hygiene/forbidden-email",
        "error",
        "Added a configured forbidden/private email address",
    ),
    (
        "pr-hygiene/lockfile-drift",
        "warn",
        "Modified lockfile without modifying its manifest in the same diff",
    ),
    (
        "pr-hygiene/unsigned-commit",
        "error",
        "Unsigned git commit when `--require-signed` is enabled",
    ),
    (
        "arch-boundary/forbid-import",
        "error",
        "Added import violating `[[arch.forbid_imports]]` in diffvet.toml",
    ),
    (
        "arch-boundary/paired-file",
        "error",
        "Modified source file without updating paired generated file",
    ),
    (
        "scope-guard/max-files",
        "error",
        "Diff exceeds configured `--max-files` limit",
    ),
    (
        "scope-guard/outside-allowed",
        "error",
        "Diff modifies a file outside configured `--allow` glob(s)",
    ),
];
