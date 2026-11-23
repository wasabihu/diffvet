use crate::config::Config;
use crate::diff::FileDiff;
use crate::finding::{Finding, Severity};
use globset::{Glob, GlobSetBuilder};

pub fn check(files: &[FileDiff], cfg: &Config) -> Vec<Finding> {
    let mut findings = Vec::new();

    if let Some(limit) = cfg.scope.max_files {
        if cfg.is_rule_enabled("scope-guard/max-files") && files.len() > limit {
            let first_file = files
                .first()
                .map(|f| f.new_path.clone())
                .unwrap_or_else(|| ".".to_string());
            findings.push(Finding {
                rule: "scope-guard/max-files".to_string(),
                severity: Severity::Error,
                file: first_file,
                line: 1,
                message: format!(
                    "diff touches {} files, exceeding configured scope limit of {limit}",
                    files.len()
                ),
                hint: "split unrelated changes out of this PR or raise `--max-files`".to_string(),
            });
        }
    }

    if !cfg.scope.allow.is_empty() && cfg.is_rule_enabled("scope-guard/outside-allowed") {
        let mut builder = GlobSetBuilder::new();
        for pat in &cfg.scope.allow {
            if let Ok(g) = Glob::new(pat) {
                builder.add(g);
            }
        }
        if let Ok(set) = builder.build() {
            for f in files {
                if !set.is_match(&f.new_path) {
                    findings.push(Finding {
                        rule: "scope-guard/outside-allowed".to_string(),
                        severity: Severity::Error,
                        file: f.new_path.clone(),
                        line: 1,
                        message: format!("file `{}` is outside allowed scope patterns", f.new_path),
                        hint: "revert out-of-scope edits or expand `--allow`".to_string(),
                    });
                }
            }
        }
    }

    findings
}
