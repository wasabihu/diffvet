// Negative-control test matrix (inspired by k15's control-group verification):
// Every guard rule and config toggle is tested in BOTH states on the exact same
// violating diff:
//   1. Enabled  -> MUST catch the exact expected rule ID (and fail report when Error).
//   2. Disabled -> MUST release that exact rule ID (proving the toggle is real and the
//                  guard is not accidentally masked by another rule or dead code).
use diffvet::config::{ArchConfig, Config, ForbidImportRule, PairedFilesRule, ScopeConfig};
use diffvet::diff::parse_unified_diff;
use diffvet::finding::Severity;
use diffvet::rules::vet_diffs;
use std::collections::HashMap;

fn rule_ids(report: &diffvet::finding::Report) -> Vec<&str> {
    report.findings.iter().map(|f| f.rule.as_str()).collect()
}

#[test]
fn negative_control_test_integrity_toggles_and_rule_disables() {
    let src = "\
#[test]
#[ignore]
fn skipped_case() {
    assert_eq!(1, 1);
}

#[test]
fn empty_case() {
    let _x = 42;
}

#[test]
fn weakened_case() {
    // assert_eq!(actual, expected);
    let _y = 1;
}
";
    let diff = "\
diff --git a/tests/ctrl.rs b/tests/ctrl.rs
--- a/tests/ctrl.rs
+++ b/tests/ctrl.rs
@@ -1,0 +1,11 @@
+#[test]
+#[ignore]
+fn skipped_case() {
+    assert_eq!(1, 1);
+}
+
+#[test]
+fn empty_case() {
+    let _x = 42;
+}
@@ -13,1 +13,2 @@
-    assert_eq!(actual, expected);
+    // assert_eq!(actual, expected);
+    let _y = 1;
";
    let files = parse_unified_diff(diff);
    let mut sources = HashMap::new();
    sources.insert("tests/ctrl.rs".to_string(), src.to_string());

    // Armed: all three rules fire and fail the gate.
    let armed = vet_diffs(&files, &sources, &Config::default(), false);
    assert!(!armed.ok);
    let ids = rule_ids(&armed);
    assert!(ids.contains(&"test-integrity/skipped-test"));
    assert!(ids.contains(&"test-integrity/assertionless-test"));
    assert!(ids.contains(&"test-integrity/deleted-assertion"));

    // Control 1: disable only `check_skipped_tests` -> only skipped-test disappears.
    let mut cfg_no_skip = Config::default();
    cfg_no_skip.test_integrity.check_skipped_tests = false;
    let ctrl_skip = vet_diffs(&files, &sources, &cfg_no_skip, false);
    let ids_skip = rule_ids(&ctrl_skip);
    assert!(!ids_skip.contains(&"test-integrity/skipped-test"));
    assert!(ids_skip.contains(&"test-integrity/assertionless-test"));
    assert!(ids_skip.contains(&"test-integrity/deleted-assertion"));

    // Control 2: disable only `check_assertionless_tests`.
    let mut cfg_no_empty = Config::default();
    cfg_no_empty.test_integrity.check_assertionless_tests = false;
    let ctrl_empty = vet_diffs(&files, &sources, &cfg_no_empty, false);
    let ids_empty = rule_ids(&ctrl_empty);
    assert!(ids_empty.contains(&"test-integrity/skipped-test"));
    assert!(!ids_empty.contains(&"test-integrity/assertionless-test"));
    assert!(ids_empty.contains(&"test-integrity/deleted-assertion"));

    // Control 3: disable only `check_deleted_assertions`.
    let mut cfg_no_del = Config::default();
    cfg_no_del.test_integrity.check_deleted_assertions = false;
    let ctrl_del = vet_diffs(&files, &sources, &cfg_no_del, false);
    let ids_del = rule_ids(&ctrl_del);
    assert!(ids_del.contains(&"test-integrity/skipped-test"));
    assert!(ids_del.contains(&"test-integrity/assertionless-test"));
    assert!(!ids_del.contains(&"test-integrity/deleted-assertion"));

    // Control 4: master toggle off -> all test-integrity findings cleared.
    let mut cfg_off = Config::default();
    cfg_off.test_integrity.enabled = false;
    let ctrl_off = vet_diffs(&files, &sources, &cfg_off, false);
    assert!(ctrl_off.ok);
    assert!(ctrl_off.findings.is_empty());
}

#[test]
fn negative_control_slop_guard_toggles_and_strict_unwrap_escalation() {
    let rs_src = "\
pub fn risky(v: Option<i32>) -> i32 {
    dbg!(&v);
    v.unwrap()
}
";
    let rs_diff = "\
diff --git a/src/risky.rs b/src/risky.rs
new file mode 100644
--- /dev/null
+++ b/src/risky.rs
@@ -0,0 +1,4 @@
+pub fn risky(v: Option<i32>) -> i32 {
+    dbg!(&v);
+    v.unwrap()
+}
";
    let ts_src = "\
export function f(x: unknown) {
  try {
    // @ts-ignore
    return x as any;
  } catch (e) {}
}
";
    let ts_diff = "\
diff --git a/src/f.ts b/src/f.ts
new file mode 100644
--- /dev/null
+++ b/src/f.ts
@@ -0,0 +1,6 @@
+export function f(x: unknown) {
+  try {
+    // @ts-ignore
+    return x as any;
+  } catch (e) {}
+}
";
    let files = parse_unified_diff(&format!("{rs_diff}{ts_diff}"));
    let mut sources = HashMap::new();
    sources.insert("src/risky.rs".to_string(), rs_src.to_string());
    sources.insert("src/f.ts".to_string(), ts_src.to_string());

    // Armed default: unwrap is Warn, others are Error.
    let armed = vet_diffs(&files, &sources, &Config::default(), false);
    assert!(!armed.ok);
    let unwrap_finding = armed
        .findings
        .iter()
        .find(|f| f.rule == "slop-guard/rust-unwrap")
        .expect("rust-unwrap should fire when enabled");
    assert_eq!(unwrap_finding.severity, Severity::Warn);
    let ids = rule_ids(&armed);
    assert!(ids.contains(&"slop-guard/rust-debug-or-todo"));
    assert!(ids.contains(&"slop-guard/ts-ignore"));
    assert!(ids.contains(&"slop-guard/ts-as-any"));
    assert!(ids.contains(&"slop-guard/empty-catch"));

    // Control 1: `strict_unwrap = true` escalates rust-unwrap to Error on an unwrap-only diff.
    let unwrap_only_src = "pub fn only_unwrap(v: Option<i32>) -> i32 { v.unwrap() }\n";
    let unwrap_only_diff = "\
diff --git a/src/u.rs b/src/u.rs
new file mode 100644
--- /dev/null
+++ b/src/u.rs
@@ -0,0 +1 @@
+pub fn only_unwrap(v: Option<i32>) -> i32 { v.unwrap() }
";
    let u_files = parse_unified_diff(unwrap_only_diff);
    let mut u_sources = HashMap::new();
    u_sources.insert("src/u.rs".to_string(), unwrap_only_src.to_string());

    let default_u = vet_diffs(&u_files, &u_sources, &Config::default(), false);
    assert!(
        default_u.ok,
        "default strict_unwrap=false leaves unwrap as warning"
    );
    assert_eq!(default_u.warnings, 1);

    let mut strict_cfg = Config::default();
    strict_cfg.slop_guard.strict_unwrap = true;
    let strict_u = vet_diffs(&u_files, &u_sources, &strict_cfg, false);
    assert!(
        !strict_u.ok,
        "strict_unwrap=true must turn unwrap into blocking error"
    );
    assert_eq!(strict_u.errors, 1);

    // Control 2: disabling sub-toggles removes only their corresponding rule families.
    let mut sub_off = Config::default();
    sub_off.slop_guard.check_rust_unwrap = false;
    sub_off.slop_guard.check_empty_catch = false;
    sub_off.slop_guard.check_ts_escape_hatches = false;
    let ctrl_sub = vet_diffs(&files, &sources, &sub_off, false);
    let ids_sub = rule_ids(&ctrl_sub);
    assert!(!ids_sub.contains(&"slop-guard/rust-unwrap"));
    assert!(!ids_sub.contains(&"slop-guard/empty-catch"));
    assert!(!ids_sub.contains(&"slop-guard/ts-ignore"));
    assert!(!ids_sub.contains(&"slop-guard/ts-as-any"));
    assert!(ids_sub.contains(&"slop-guard/rust-debug-or-todo"));

    // Control 2b: disabling `check_debug_prints` silences `dbg!()` without silencing `rust-unwrap`.
    let mut debug_off = Config::default();
    debug_off.slop_guard.check_debug_prints = false;
    let ctrl_debug = vet_diffs(&files, &sources, &debug_off, false);
    let ids_debug = rule_ids(&ctrl_debug);
    assert!(!ids_debug.contains(&"slop-guard/rust-debug-or-todo"));
    assert!(ids_debug.contains(&"slop-guard/rust-unwrap"));

    // Control 3: master toggle off clears all slop findings.
    let mut all_off = Config::default();
    all_off.slop_guard.enabled = false;
    let ctrl_off = vet_diffs(&files, &sources, &all_off, false);
    assert!(ctrl_off.ok);
    assert!(ctrl_off.findings.is_empty());
}

#[test]
fn negative_control_pr_hygiene_arch_and_scope_toggles() {
    let fake_token = format!("{}_{}", "ghp", "abcdefghijklmnopqrstuvwxyz0123456789");
    let real_path = format!("/{}/real_owner/private/data.txt", "Users");
    let diff = format!(
        "\
diff --git a/kernel/entry.ts b/kernel/entry.ts
new file mode 100644
--- /dev/null
+++ b/kernel/entry.ts
@@ -0,0 +1,3 @@
+import {{ helper }} from '../plugins/secret';
+const P = \"{real_path}\";
+const T = \"{fake_token}\";
diff --git a/docs/extra.md b/docs/extra.md
new file mode 100644
--- /dev/null
+++ b/docs/extra.md
@@ -0,0 +1 @@
+extra file outside scope
diff --git a/Cargo.lock b/Cargo.lock
--- a/Cargo.lock
+++ b/Cargo.lock
@@ -1 +1 @@
-version = \"0.1.0\"
+version = \"0.1.1\"
"
    );
    let files = parse_unified_diff(&diff);
    let mut sources = HashMap::new();
    sources.insert(
        "kernel/entry.ts".to_string(),
        format!("import {{ helper }} from '../plugins/secret';\nconst P = \"{real_path}\";\nconst T = \"{fake_token}\";\n"),
    );

    let armed_cfg = Config {
        arch: ArchConfig {
            enabled: true,
            forbid_imports: vec![ForbidImportRule {
                from: "kernel/**".to_string(),
                deny: vec!["plugins/".to_string()],
                reason: "Kernel cannot import plugins".to_string(),
            }],
            paired_files: vec![PairedFilesRule {
                source: "kernel/entry.ts".to_string(),
                generated: "kernel/entry.gen.ts".to_string(),
                reason: "Regenerate entry.gen.ts".to_string(),
            }],
        },
        scope: ScopeConfig {
            max_files: Some(1),
            allow: vec!["kernel/**".to_string()],
        },
        ..Default::default()
    };

    // Armed: every hygiene, arch, and scope guard triggers.
    let armed = vet_diffs(&files, &sources, &armed_cfg, false);
    assert!(!armed.ok);
    let ids = rule_ids(&armed);
    assert!(ids.contains(&"pr-hygiene/abs-path"));
    assert!(ids.contains(&"pr-hygiene/secret-leak"));
    assert!(ids.contains(&"pr-hygiene/lockfile-drift"));
    assert!(ids.contains(&"arch-boundary/forbid-import"));
    assert!(ids.contains(&"arch-boundary/paired-file"));
    assert!(ids.contains(&"scope-guard/max-files"));
    assert!(ids.contains(&"scope-guard/outside-allowed"));

    // Control: selectively disabling rules via `disable_rules` & toggles releases ONLY them.
    let mut ctrl_cfg = armed_cfg;
    ctrl_cfg.pr_hygiene.check_secrets = false;
    ctrl_cfg.pr_hygiene.check_lockfiles = false;
    ctrl_cfg.arch.enabled = false;
    ctrl_cfg.disable_rules = vec![
        "pr-hygiene/abs-path".to_string(),
        "scope-guard/max-files".to_string(),
    ];
    let ctrl = vet_diffs(&files, &sources, &ctrl_cfg, false);
    let ctrl_ids = rule_ids(&ctrl);
    assert!(!ctrl_ids.contains(&"pr-hygiene/abs-path"));
    assert!(!ctrl_ids.contains(&"pr-hygiene/secret-leak"));
    assert!(!ctrl_ids.contains(&"pr-hygiene/lockfile-drift"));
    assert!(!ctrl_ids.contains(&"arch-boundary/forbid-import"));
    assert!(!ctrl_ids.contains(&"arch-boundary/paired-file"));
    assert!(!ctrl_ids.contains(&"scope-guard/max-files"));
    // `scope-guard/outside-allowed` was NOT disabled and must still fail the gate.
    assert!(ctrl_ids.contains(&"scope-guard/outside-allowed"));
    assert!(!ctrl.ok);
}

#[test]
fn negative_control_cross_file_test_tampering_toggles_and_fail_on_warn() {
    let prod_src = "pub fn price(x: i32) -> i32 { x - 5 }\n";
    let test_src = "\
#[test]
fn test_price() {
    assert_eq!(price(100), 95);
}
";
    let diff = "\
diff --git a/src/price.rs b/src/price.rs
--- a/src/price.rs
+++ b/src/price.rs
@@ -1 +1 @@
-pub fn price(x: i32) -> i32 { x }
+pub fn price(x: i32) -> i32 { x - 5 }
diff --git a/tests/price_test.rs b/tests/price_test.rs
--- a/tests/price_test.rs
+++ b/tests/price_test.rs
@@ -3 +3 @@
-    assert_eq!(price(100), 100);
+    assert_eq!(price(100), 95);
@@ -6,4 +5,0 @@
-#[test]
-fn test_removed_case() {
-    assert_eq!(price(10), 10);
-}
";
    let files = parse_unified_diff(diff);
    let mut sources = HashMap::new();
    sources.insert("src/price.rs".to_string(), prod_src.to_string());
    sources.insert("tests/price_test.rs".to_string(), test_src.to_string());

    // Armed default: both warnings fire, ok stays true unless --fail-on-warn is enabled.
    let armed = vet_diffs(&files, &sources, &Config::default(), false);
    assert!(armed.ok);
    assert_eq!(armed.errors, 0);
    let ids = rule_ids(&armed);
    assert!(ids.contains(&"test-integrity/mutated-assertion"));
    assert!(ids.contains(&"test-integrity/deleted-test"));
    assert!(armed.findings.iter().all(|f| f.severity == Severity::Warn));

    // Strict mode (--fail-on-warn): same findings block the gate.
    let strict = vet_diffs(&files, &sources, &Config::default(), true);
    assert!(!strict.ok);

    // Control 1: disable only `check_mutated_assertions`.
    let mut cfg_no_mut = Config::default();
    cfg_no_mut.test_integrity.check_mutated_assertions = false;
    let ctrl_mut = vet_diffs(&files, &sources, &cfg_no_mut, false);
    let ids_mut = rule_ids(&ctrl_mut);
    assert!(!ids_mut.contains(&"test-integrity/mutated-assertion"));
    assert!(ids_mut.contains(&"test-integrity/deleted-test"));

    // Control 2: disable only `check_deleted_tests`.
    let mut cfg_no_del = Config::default();
    cfg_no_del.test_integrity.check_deleted_tests = false;
    let ctrl_del = vet_diffs(&files, &sources, &cfg_no_del, false);
    let ids_del = rule_ids(&ctrl_del);
    assert!(ids_del.contains(&"test-integrity/mutated-assertion"));
    assert!(!ids_del.contains(&"test-integrity/deleted-test"));

    // Control 3: disable via `disable_rules` rule ID.
    let cfg_dis = Config {
        disable_rules: vec!["test-integrity/mutated-assertion".to_string()],
        ..Default::default()
    };
    let ctrl_dis = vet_diffs(&files, &sources, &cfg_dis, false);
    let ids_dis = rule_ids(&ctrl_dis);
    assert!(!ids_dis.contains(&"test-integrity/mutated-assertion"));
    assert!(ids_dis.contains(&"test-integrity/deleted-test"));

    // Control 4: master toggle off clears all test-integrity warnings.
    let mut cfg_off = Config::default();
    cfg_off.test_integrity.enabled = false;
    let ctrl_off = vet_diffs(&files, &sources, &cfg_off, false);
    assert!(ctrl_off.findings.is_empty());
}
