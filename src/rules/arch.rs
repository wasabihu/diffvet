use crate::ast::collect_added_imports;
use crate::config::Config;
use crate::diff::FileDiff;
use crate::finding::{Finding, Severity};
use crate::lang::Lang;
use globset::Glob;
use std::collections::HashMap;

pub fn check(files: &[FileDiff], sources: &HashMap<String, String>, cfg: &Config) -> Vec<Finding> {
    if !cfg.arch.enabled {
        return Vec::new();
    }

    let mut findings = Vec::new();

    // 1. Forbidden imports boundary check.
    if cfg.is_rule_enabled("arch-boundary/forbid-import") {
        for rule in &cfg.arch.forbid_imports {
            let Ok(glob) = Glob::new(&rule.from) else {
                continue;
            };
            let matcher = glob.compile_matcher();

            for file in files {
                if file.is_deleted || file.is_binary || !matcher.is_match(&file.new_path) {
                    continue;
                }
                let lang = Lang::from_path(&file.new_path);
                let added_nums = file.added_line_numbers();
                let imports: Vec<(usize, String)> = if lang.is_supported_ast() {
                    sources
                        .get(&file.new_path)
                        .map(|src| collect_added_imports(lang, src, &added_nums))
                        .unwrap_or_default()
                } else {
                    file.hunks
                        .iter()
                        .flat_map(|h| h.added.iter())
                        .filter(|a| {
                            let t = a.content.trim_start();
                            t.starts_with("import ")
                                || t.starts_with("from ")
                                || t.starts_with("use ")
                                || t.contains("require(")
                        })
                        .map(|a| (a.line_no, a.content.clone()))
                        .collect()
                };

                for (line, stmt) in imports {
                    for denied in &rule.deny {
                        if stmt.contains(denied) {
                            let reason = if rule.reason.is_empty() {
                                format!("files matching `{}` must not import `{denied}`", rule.from)
                            } else {
                                rule.reason.clone()
                            };
                            findings.push(Finding {
                                rule: "arch-boundary/forbid-import".to_string(),
                                severity: Severity::Error,
                                file: file.new_path.clone(),
                                line,
                                message: format!(
                                    "disallowed import `{denied}` in `{}`",
                                    file.new_path
                                ),
                                hint: reason,
                            });
                            break;
                        }
                    }
                }
            }
        }
    }

    // 2. Paired source/generated file drift check.
    if cfg.is_rule_enabled("arch-boundary/paired-file") {
        for rule in &cfg.arch.paired_files {
            let (Ok(src_glob), Ok(gen_glob)) =
                (Glob::new(&rule.source), Glob::new(&rule.generated))
            else {
                continue;
            };
            let src_matcher = src_glob.compile_matcher();
            let gen_matcher = gen_glob.compile_matcher();

            let matched_sources: Vec<&FileDiff> = files
                .iter()
                .filter(|f| !f.is_deleted && src_matcher.is_match(&f.new_path))
                .collect();
            if matched_sources.is_empty() {
                continue;
            }
            let has_generated = files
                .iter()
                .any(|f| !f.is_deleted && gen_matcher.is_match(&f.new_path));
            if !has_generated {
                let first = matched_sources[0];
                let reason = if rule.reason.is_empty() {
                    format!(
                        "modifying `{}` requires updating `{}` in the same diff",
                        rule.source, rule.generated
                    )
                } else {
                    rule.reason.clone()
                };
                findings.push(Finding {
                    rule: "arch-boundary/paired-file".to_string(),
                    severity: Severity::Error,
                    file: first.new_path.clone(),
                    line: first.hunks.first().map(|h| h.new_start.max(1)).unwrap_or(1),
                    message: format!(
                        "changed `{}` without updating paired file `{}`",
                        first.new_path, rule.generated
                    ),
                    hint: reason,
                });
            }
        }
    }

    findings
}
