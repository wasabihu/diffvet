use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub ignore: Vec<String>,
    pub disable_rules: Vec<String>,
    pub test_integrity: TestIntegrityConfig,
    pub slop_guard: SlopGuardConfig,
    pub pr_hygiene: PrHygieneConfig,
    pub loop_guard: LoopGuardConfig,
    pub arch: ArchConfig,
    pub scope: ScopeConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LoopGuardConfig {
    pub enabled: bool,
    pub check_suppression_added: bool,
    pub check_gate_tampering: bool,
}

impl Default for LoopGuardConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            check_suppression_added: true,
            check_gate_tampering: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TestIntegrityConfig {
    pub enabled: bool,
    pub check_deleted_assertions: bool,
    pub check_skipped_tests: bool,
    pub check_assertionless_tests: bool,
    pub check_mutated_assertions: bool,
    pub check_deleted_tests: bool,
}

impl Default for TestIntegrityConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            check_deleted_assertions: true,
            check_skipped_tests: true,
            check_assertionless_tests: true,
            check_mutated_assertions: true,
            check_deleted_tests: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SlopGuardConfig {
    pub enabled: bool,
    pub check_empty_catch: bool,
    pub check_rust_unwrap: bool,
    pub check_ts_escape_hatches: bool,
    pub check_debug_prints: bool,
    /// When true, production `.unwrap()` / `.expect()` is Warning instead of Error (default: Warn to keep false positives low; `todo!()`/`dbg!()`/`empty catch` are Error).
    pub strict_unwrap: bool,
}

impl Default for SlopGuardConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            check_empty_catch: true,
            check_rust_unwrap: true,
            check_ts_escape_hatches: true,
            check_debug_prints: true,
            strict_unwrap: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PrHygieneConfig {
    pub enabled: bool,
    pub check_abs_paths: bool,
    pub check_secrets: bool,
    pub check_lockfiles: bool,
    pub require_signed: bool,
    pub forbid_emails: Vec<String>,
}

impl Default for PrHygieneConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            check_abs_paths: true,
            check_secrets: true,
            check_lockfiles: true,
            require_signed: false,
            forbid_emails: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ArchConfig {
    pub enabled: bool,
    pub forbid_imports: Vec<ForbidImportRule>,
    pub paired_files: Vec<PairedFilesRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForbidImportRule {
    pub from: String,
    pub deny: Vec<String>,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairedFilesRule {
    pub source: String,
    pub generated: String,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ScopeConfig {
    pub max_files: Option<usize>,
    pub allow: Vec<String>,
}

impl Config {
    pub fn load_from_repo(repo_root: &Path, explicit_path: Option<&Path>) -> Result<Self, String> {
        let path = match explicit_path {
            Some(p) => {
                if !p.is_file() {
                    return Err(format!("config file not found: {}", p.display()));
                }
                Some(p.to_path_buf())
            }
            None => {
                let candidate = repo_root.join("diffvet.toml");
                if candidate.is_file() {
                    Some(candidate)
                } else {
                    let dot = repo_root.join(".diffvet.toml");
                    if dot.is_file() {
                        Some(dot)
                    } else {
                        None
                    }
                }
            }
        };

        let mut cfg = match path {
            Some(p) => {
                let raw = fs::read_to_string(&p)
                    .map_err(|e| format!("failed to read {}: {e}", p.display()))?;
                toml::from_str::<Config>(&raw)
                    .map_err(|e| format!("invalid TOML in {}: {e}", p.display()))?
            }
            None => Config::default(),
        };

        // Auto-enable arch when rules are declared even if `enabled` wasn't spelled out.
        if !cfg.arch.forbid_imports.is_empty() || !cfg.arch.paired_files.is_empty() {
            cfg.arch.enabled = true;
        }
        Ok(cfg)
    }

    pub fn disabled_set(&self) -> HashSet<String> {
        self.disable_rules
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .collect()
    }

    pub fn is_rule_enabled(&self, rule_id: &str) -> bool {
        let disabled = self.disabled_set();
        if disabled.contains(&rule_id.to_ascii_lowercase()) {
            return false;
        }
        if let Some((prefix, _)) = rule_id.split_once('/') {
            if disabled.contains(&prefix.to_ascii_lowercase()) {
                return false;
            }
        }
        true
    }
}

pub const STARTER_CONFIG: &str = r#"# diffvet configuration — deterministic 50ms PR & AI-diff gate
# Docs: https://github.com/wasabihu/diffvet

ignore = [
  "target/**",
  "dist/**",
  "build/**",
  "vendor/**",
  "**/generated/**",
]

[test_integrity]
enabled = true
check_deleted_assertions = true
check_skipped_tests = true
check_assertionless_tests = true
check_mutated_assertions = true
check_deleted_tests = true

[slop_guard]
enabled = true
check_empty_catch = true
check_rust_unwrap = true
check_ts_escape_hatches = true
check_debug_prints = true
strict_unwrap = false

[pr_hygiene]
enabled = true
check_abs_paths = true
check_secrets = true
check_lockfiles = true
require_signed = false
forbid_emails = []

[loop_guard]
enabled = true
check_suppression_added = true
check_gate_tampering = true

# Example architectural boundaries (uncomment and tailor to your repo):
# [[arch.forbid_imports]]
# from = "kernel/**"
# deny = ["plugins/", "reqwest", "http"]
# reason = "Kernel must remain pure and never import plugins or perform network I/O."
#
# [[arch.paired_files]]
# source = "pkg/parser/parser.y"
# generated = "pkg/parser/parser.go"
# reason = "Regenerate parser.go via `make parser` whenever parser.y changes."
"#;
