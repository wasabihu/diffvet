use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Warn,
    Error,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Severity::Error => write!(f, "error"),
            Severity::Warn => write!(f, "warn"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub rule: String,
    pub severity: Severity,
    pub file: String,
    pub line: usize,
    pub message: String,
    pub hint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    pub ok: bool,
    pub files_checked: usize,
    pub added_lines: usize,
    pub errors: usize,
    pub warnings: usize,
    pub elapsed_ms: u64,
    pub findings: Vec<Finding>,
}

impl Report {
    pub fn from_findings(
        files_checked: usize,
        added_lines: usize,
        elapsed_ms: u64,
        mut findings: Vec<Finding>,
        fail_on_warn: bool,
    ) -> Self {
        findings.sort_by(|a, b| {
            b.severity
                .cmp(&a.severity)
                .then_with(|| a.file.cmp(&b.file))
                .then_with(|| a.line.cmp(&b.line))
                .then_with(|| a.rule.cmp(&b.rule))
        });
        let errors = findings
            .iter()
            .filter(|f| f.severity == Severity::Error)
            .count();
        let warnings = findings
            .iter()
            .filter(|f| f.severity == Severity::Warn)
            .count();
        let ok = errors == 0 && (!fail_on_warn || warnings == 0);
        Self {
            ok,
            files_checked,
            added_lines,
            errors,
            warnings,
            elapsed_ms,
            findings,
        }
    }

    /// Compact human-readable terminal report.
    pub fn render_human(&self) -> String {
        if self.findings.is_empty() {
            return format!(
                "diffvet: PASS ({} files, +{} lines, {}ms)\n",
                self.files_checked, self.added_lines, self.elapsed_ms
            );
        }
        let mut out = String::new();
        for f in &self.findings {
            let sev = match f.severity {
                Severity::Error => "ERROR",
                Severity::Warn => "WARN ",
            };
            out.push_str(&format!(
                "{sev}  {}:{}  [{}]  {}\n       hint: {}\n",
                f.file, f.line, f.rule, f.message, f.hint
            ));
        }
        let status = if self.ok { "PASS" } else { "FAIL" };
        out.push_str(&format!(
            "\ndiffvet: {status} — {} error(s), {} warning(s) across {} files (+{} lines, {}ms)\n",
            self.errors, self.warnings, self.files_checked, self.added_lines, self.elapsed_ms
        ));
        out
    }

    /// Ultra-compact JSON payload tailored for coding agent hooks (minimal tokens).
    pub fn render_agent_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{\"ok\":false}".to_string()) + "\n"
    }
}
