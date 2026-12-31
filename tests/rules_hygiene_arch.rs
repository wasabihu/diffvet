// Guards: pr-hygiene (abs host paths with placeholder allowlist, secret prefixes, forbidden emails,
// lockfile drift), arch-boundary (AST forbid_imports & paired_files), and scope-guard.
use diffvet::config::{ArchConfig, Config, ForbidImportRule, PairedFilesRule, ScopeConfig};
use diffvet::diff::parse_unified_diff;
use diffvet::rules::vet_diffs;
use std::collections::HashMap;

#[test]
fn pr_hygiene_blocks_real_abs_paths_secrets_and_emails_while_allowing_placeholders() {
    let fake_token = format!("{}_{}", "ghp", "1234567890abcdefghijklmnopqrstuvwxyz");
    let sample_real_path = format!("/{}/jdoe_real_dev/secrets/key.json", "Users");
    let diff = format!(
        "\
diff --git a/src/cfg.py b/src/cfg.py
new file mode 100644
--- /dev/null
+++ b/src/cfg.py
@@ -0,0 +1,6 @@
+DOC_EXAMPLE = \"/Users/alice/project/data\"
+REAL_PATH = \"{sample_real_path}\"
+TOKEN = \"{fake_token}\"
+CONTACT = \"private.personal@secretmail.org\"
+SAFE = \"/home/runner/work/repo\"
+NESTED_REL = \"~/.profiles/<p>/home/.gemini/config\"
"
    );
    let files = parse_unified_diff(&diff);
    let mut cfg = Config::default();
    cfg.pr_hygiene.forbid_emails = vec!["private.personal@secretmail.org".to_string()];

    let report = vet_diffs(&files, &HashMap::new(), &cfg, false);
    assert!(!report.ok);
    let hits: Vec<(usize, &str)> = report
        .findings
        .iter()
        .map(|f| (f.line, f.rule.as_str()))
        .collect();
    assert!(hits.contains(&(2, "pr-hygiene/abs-path")));
    assert!(hits.contains(&(3, "pr-hygiene/secret-leak")));
    assert!(hits.contains(&(4, "pr-hygiene/forbidden-email")));
    // Placeholders and nested `/home/.gemini/` dotfiles must not false-positive.
    assert!(!hits.iter().any(|(l, _)| *l == 1 || *l == 5 || *l == 6));
}

#[test]
fn pr_hygiene_warns_on_orphan_lockfile_drift_only_when_manifest_untouched() {
    let orphan_diff = "\
diff --git a/package-lock.json b/package-lock.json
--- a/package-lock.json
+++ b/package-lock.json
@@ -1 +1 @@
-\"version\": \"1.0.0\"
+\"version\": \"1.0.1\"
";
    let report = vet_diffs(
        &parse_unified_diff(orphan_diff),
        &HashMap::new(),
        &Config::default(),
        false,
    );
    assert!(report.ok); // warning by default
    assert_eq!(report.warnings, 1);
    assert_eq!(report.findings[0].rule, "pr-hygiene/lockfile-drift");

    let paired_diff = format!(
        "{orphan_diff}diff --git a/package.json b/package.json\n--- a/package.json\n+++ b/package.json\n@@ -1 +1 @@\n-\"a\": \"1\"\n+\"a\": \"2\"\n"
    );
    let report2 = vet_diffs(
        &parse_unified_diff(&paired_diff),
        &HashMap::new(),
        &Config::default(),
        false,
    );
    assert_eq!(report2.warnings, 0);
}

#[test]
fn arch_boundary_blocks_forbidden_imports_and_unpaired_generated_files() {
    let kernel_src = "\
import { sendWecom } from '../plugins/wecom';
export function decide() { return sendWecom; }
";
    let diff = "\
diff --git a/kernel/decide.ts b/kernel/decide.ts
new file mode 100644
--- /dev/null
+++ b/kernel/decide.ts
@@ -0,0 +1,2 @@
+import { sendWecom } from '../plugins/wecom';
+export function decide() { return sendWecom; }
diff --git a/pkg/parser/parser.y b/pkg/parser/parser.y
--- a/pkg/parser/parser.y
+++ b/pkg/parser/parser.y
@@ -10 +10 @@
-Stmt: A
+Stmt: A | B
";
    let files = parse_unified_diff(diff);
    let mut sources = HashMap::new();
    sources.insert("kernel/decide.ts".to_string(), kernel_src.to_string());

    let cfg = Config {
        arch: ArchConfig {
            enabled: true,
            forbid_imports: vec![ForbidImportRule {
                from: "kernel/**".to_string(),
                deny: vec!["plugins/".to_string()],
                reason: "Kernel must never import plugins.".to_string(),
            }],
            paired_files: vec![PairedFilesRule {
                source: "pkg/parser/parser.y".to_string(),
                generated: "pkg/parser/parser.go".to_string(),
                reason: "Run `make parser` after editing parser.y.".to_string(),
            }],
        },
        ..Default::default()
    };

    let report = vet_diffs(&files, &sources, &cfg, false);
    assert!(!report.ok);
    let ids: Vec<&str> = report.findings.iter().map(|f| f.rule.as_str()).collect();
    assert!(ids.contains(&"arch-boundary/forbid-import"));
    assert!(ids.contains(&"arch-boundary/paired-file"));
}

#[test]
fn scope_guard_enforces_max_files_and_allow_globs() {
    let diff = "\
diff --git a/src/a.rs b/src/a.rs
--- a/src/a.rs
+++ b/src/a.rs
@@ -1 +1 @@
-let a = 1;
+let a = 2;
diff --git a/docs/readme.md b/docs/readme.md
--- a/docs/readme.md
+++ b/docs/readme.md
@@ -1 +1 @@
-hi
+hello
";
    let cfg = Config {
        scope: ScopeConfig {
            max_files: Some(1),
            allow: vec!["src/**".to_string()],
        },
        ..Default::default()
    };
    let report = vet_diffs(&parse_unified_diff(diff), &HashMap::new(), &cfg, false);
    assert!(!report.ok);
    let ids: Vec<&str> = report.findings.iter().map(|f| f.rule.as_str()).collect();
    assert!(ids.contains(&"scope-guard/max-files"));
    assert!(ids.contains(&"scope-guard/outside-allowed"));
}

#[test]
fn report_truncation_preserves_errors_before_warnings_and_omits_zero_truncated_in_json() {
    use diffvet::finding::{Finding, Report, Severity};

    let findings = vec![
        Finding {
            rule: "slop-guard/rust-unwrap".to_string(),
            severity: Severity::Warn,
            file: "src/a.rs".to_string(),
            line: 10,
            message: "w1".to_string(),
            hint: "h".to_string(),
        },
        Finding {
            rule: "slop-guard/rust-debug-or-todo".to_string(),
            severity: Severity::Error,
            file: "src/b.rs".to_string(),
            line: 5,
            message: "e1".to_string(),
            hint: "h".to_string(),
        },
        Finding {
            rule: "slop-guard/rust-unwrap".to_string(),
            severity: Severity::Warn,
            file: "src/c.rs".to_string(),
            line: 20,
            message: "w2".to_string(),
            hint: "h".to_string(),
        },
        Finding {
            rule: "pr-hygiene/secret-leak".to_string(),
            severity: Severity::Error,
            file: "src/d.rs".to_string(),
            line: 1,
            message: "e2".to_string(),
            hint: "h".to_string(),
        },
    ];

    let mut report = Report::from_findings(4, 10, 7, findings, false);
    // Untruncated report MUST omit `truncated` from JSON for v0.1 backward compatibility.
    let v01_json: serde_json::Value =
        serde_json::from_str(&report.render_agent_json()).expect("valid json");
    assert!(v01_json.get("truncated").is_none());
    assert_eq!(v01_json["findings"].as_array().unwrap().len(), 4);

    // Truncating to 2 retains both Errors and records `truncated: 2` while keeping totals intact.
    report.truncate_findings(2);
    assert!(!report.ok);
    assert_eq!(report.errors, 2);
    assert_eq!(report.warnings, 2);
    assert_eq!(report.truncated, 2);
    assert_eq!(report.findings.len(), 2);
    assert!(report
        .findings
        .iter()
        .all(|f| f.severity == Severity::Error));

    let trunc_json: serde_json::Value =
        serde_json::from_str(&report.render_agent_json()).expect("valid json");
    assert_eq!(trunc_json["truncated"], 2);
    assert_eq!(trunc_json["errors"], 2);
    assert_eq!(trunc_json["warnings"], 2);
    assert_eq!(trunc_json["findings"].as_array().unwrap().len(), 2);
}
