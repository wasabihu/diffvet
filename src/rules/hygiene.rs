use crate::config::Config;
use crate::diff::FileDiff;
use crate::finding::{Finding, Severity};
use crate::lang::is_lockfile;
use regex::Regex;
use std::collections::HashSet;
use std::path::Path;
use std::sync::OnceLock;

const PLACEHOLDER_USERS: &[&str] = &[
    "user",
    "username",
    "yourname",
    "your-name",
    "your_name",
    "you",
    "me",
    "name",
    "alice",
    "bob",
    "charlie",
    "example",
    "demo",
    "test",
    "dev",
    "developer",
    "runner",
    "runneradmin",
    "ubuntu",
    "ec2-user",
    "admin",
    "root",
    "foo",
    "bar",
    "jdoe",
    "johndoe",
];

fn abs_path_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?:^|[^A-Za-z0-9._/>-])(?:/Users/|/home/|C:\\Users\\)([A-Za-z][A-Za-z0-9._-]{1,31})(?:[/\\])"#,
        )
        .expect("valid abs path regex")
    })
}

fn secret_patterns() -> &'static [(&'static str, Regex)] {
    static PATS: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    PATS.get_or_init(|| {
        vec![
            (
                "GitHub personal access token",
                Regex::new(r"\bgh[pous]_[A-Za-z0-9]{30,}\b").expect("valid gh token regex"),
            ),
            (
                "GitHub fine-grained PAT",
                Regex::new(r"\bgithub_pat_[A-Za-z0-9_]{24,}\b").expect("valid gh pat regex"),
            ),
            (
                "OpenAI / Anthropic API key",
                Regex::new(r"\bsk-(?:proj-|ant-)?[A-Za-z0-9_-]{24,}\b")
                    .expect("valid api key regex"),
            ),
            (
                "AWS access key ID",
                Regex::new(r"\bAKIA[0-9A-Z]{16}\b").expect("valid aws regex"),
            ),
            (
                "Slack token",
                Regex::new(r"\bxox[baprs]-[0-9A-Za-z-]{12,}\b").expect("valid slack regex"),
            ),
            (
                "Private key PEM header",
                Regex::new(r"-----BEGIN (?:RSA |EC |OPENSSH |DSA |PGP )?PRIVATE KEY-----")
                    .expect("valid pem regex"),
            ),
        ]
    })
}

pub fn check_file(file: &FileDiff, cfg: &Config) -> Vec<Finding> {
    if !cfg.pr_hygiene.enabled || file.is_deleted || file.is_binary {
        return Vec::new();
    }

    let mut findings = Vec::new();
    let check_abs = cfg.pr_hygiene.check_abs_paths && cfg.is_rule_enabled("pr-hygiene/abs-path");
    let check_sec = cfg.pr_hygiene.check_secrets && cfg.is_rule_enabled("pr-hygiene/secret-leak");
    let check_email = !cfg.pr_hygiene.forbid_emails.is_empty()
        && cfg.is_rule_enabled("pr-hygiene/forbidden-email");

    let forbidden_emails_lower: Vec<String> = cfg
        .pr_hygiene
        .forbid_emails
        .iter()
        .map(|e| e.trim().to_ascii_lowercase())
        .filter(|e| !e.is_empty())
        .collect();

    for hunk in &file.hunks {
        for added in &hunk.added {
            let text = added.content.as_str();

            if check_abs {
                if let Some(cap) = abs_path_re().captures(text) {
                    let uname = cap.get(1).map(|m| m.as_str()).unwrap_or("");
                    let lower = uname.to_ascii_lowercase();
                    if !PLACEHOLDER_USERS.contains(&lower.as_str()) {
                        findings.push(Finding {
                            rule: "pr-hygiene/abs-path".to_string(),
                            severity: Severity::Error,
                            file: file.new_path.clone(),
                            line: added.line_no,
                            message: format!(
                                "hardcoded local home path for user `{uname}` in diff"
                            ),
                            hint: "replace with relative paths, env vars, or `Path::home()`"
                                .to_string(),
                        });
                    }
                }
            }

            if check_sec {
                for (label, re) in secret_patterns() {
                    if re.is_match(text) {
                        findings.push(Finding {
                            rule: "pr-hygiene/secret-leak".to_string(),
                            severity: Severity::Error,
                            file: file.new_path.clone(),
                            line: added.line_no,
                            message: format!("possible {label} added in diff"),
                            hint: "remove the credential immediately and load it from environment/secrets".to_string(),
                        });
                        break;
                    }
                }
            }

            if check_email {
                let lower = text.to_ascii_lowercase();
                for email in &forbidden_emails_lower {
                    if lower.contains(email) {
                        findings.push(Finding {
                            rule: "pr-hygiene/forbidden-email".to_string(),
                            severity: Severity::Error,
                            file: file.new_path.clone(),
                            line: added.line_no,
                            message: format!("forbidden email `{email}` appeared in diff"),
                            hint: "remove personal/private email from public repository history"
                                .to_string(),
                        });
                        break;
                    }
                }
            }
        }
    }

    findings
}

/// Detect lockfile modifications when no matching manifest was updated in the same diff.
pub fn check_lockfiles(files: &[FileDiff], cfg: &Config) -> Vec<Finding> {
    if !cfg.pr_hygiene.enabled
        || !cfg.pr_hygiene.check_lockfiles
        || !cfg.is_rule_enabled("pr-hygiene/lockfile-drift")
    {
        return Vec::new();
    }

    let changed_manifests: HashSet<String> = files
        .iter()
        .filter_map(|f| {
            let name = Path::new(&f.new_path).file_name()?.to_str()?;
            if matches!(
                name,
                "Cargo.toml" | "package.json" | "pyproject.toml" | "Pipfile"
            ) {
                Some(f.new_path.clone())
            } else {
                None
            }
        })
        .collect();

    let mut findings = Vec::new();
    for f in files {
        if f.is_deleted || !is_lockfile(&f.new_path) {
            continue;
        }
        let dir = Path::new(&f.new_path).parent();
        let expected_manifest = match Path::new(&f.new_path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
        {
            "Cargo.lock" => "Cargo.toml",
            "package-lock.json" | "pnpm-lock.yaml" | "yarn.lock" | "bun.lockb" | "bun.lock" => {
                "package.json"
            }
            "uv.lock" | "poetry.lock" => "pyproject.toml",
            "Pipfile.lock" => "Pipfile",
            _ => "",
        };

        let matching_manifest_changed = changed_manifests.iter().any(|m| {
            let mp = Path::new(m);
            mp.file_name().and_then(|s| s.to_str()) == Some(expected_manifest)
                && (mp.parent() == dir || expected_manifest == "Cargo.toml")
        });

        if !matching_manifest_changed {
            findings.push(Finding {
                rule: "pr-hygiene/lockfile-drift".to_string(),
                severity: Severity::Warn,
                file: f.new_path.clone(),
                line: 1,
                message: format!(
                    "lockfile `{}` changed without modifying `{expected_manifest}`",
                    f.new_path
                ),
                hint:
                    "revert unintended lockfile churn unless intentionally upgrading dependencies"
                        .to_string(),
            });
        }
    }

    findings
}
