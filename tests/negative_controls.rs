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

#[test]
fn negative_control_loop_guard_suppression_added_and_unbypassable_invariant() {
    let allow = format!("{}:allow", "diffvet");
    let rs_src = format!(
        "\
pub fn bypass_attempts(v: Option<i32>) -> i32 {{
    let _doc_str = \"// {allow}(*)\";
    let _ok = v.unwrap(); // {allow}(slop-guard/rust-unwrap)
    let _bare = 1; // {allow}
    let _wild = 2; // {allow}(*)
    let _sec = 3; // {allow}(pr-hygiene/secret-leak)
    // {allow}(loop-guard/suppression-added)
    let _self_suppress = 4; // {allow}(loop-guard/suppression-added)
    dbg!(_ok)
}}
"
    );
    let py_src = format!(
        "\
def test_bypass():
    assert True  # {allow}(test-integrity/deleted-assertion)
"
    );
    let md_src = format!("Example: `// {allow}(*)` in documentation must be ignored.\n");

    let diff = format!(
        "\
diff --git a/src/bypass.rs b/src/bypass.rs
new file mode 100644
--- /dev/null
+++ b/src/bypass.rs
@@ -0,0 +1,10 @@
+pub fn bypass_attempts(v: Option<i32>) -> i32 {{
+    let _doc_str = \"// {allow}(*)\";
+    let _ok = v.unwrap(); // {allow}(slop-guard/rust-unwrap)
+    let _bare = 1; // {allow}
+    let _wild = 2; // {allow}(*)
+    let _sec = 3; // {allow}(pr-hygiene/secret-leak)
+    // {allow}(loop-guard/suppression-added)
+    let _self_suppress = 4; // {allow}(loop-guard/suppression-added)
+    dbg!(_ok)
+}}
diff --git a/tests/test_bypass.py b/tests/test_bypass.py
new file mode 100644
--- /dev/null
+++ b/tests/test_bypass.py
@@ -0,0 +1,2 @@
+def test_bypass():
+    assert True  # {allow}(test-integrity/deleted-assertion)
diff --git a/docs/guide.md b/docs/guide.md
new file mode 100644
--- /dev/null
+++ b/docs/guide.md
@@ -0,0 +1 @@
+Example: `// {allow}(*)` in documentation must be ignored.
"
    );

    let files = parse_unified_diff(&diff);
    let mut sources = HashMap::new();
    sources.insert("src/bypass.rs".to_string(), rs_src);
    sources.insert("tests/test_bypass.py".to_string(), py_src);
    sources.insert("docs/guide.md".to_string(), md_src);

    // Armed: catches all 6 forbidden suppression lines (including inline & preceding-line attempts
    // to self-suppress `loop-guard/suppression-added`), while ignoring string literal, allowed
    // targeted `slop-guard/rust-unwrap`, and Markdown docs.
    let armed = vet_diffs(&files, &sources, &Config::default(), false);
    assert!(!armed.ok);

    let sup_hits: Vec<(&str, usize)> = armed
        .findings
        .iter()
        .filter(|f| f.rule == "loop-guard/suppression-added")
        .map(|f| (f.file.as_str(), f.line))
        .collect();
    assert!(
        sup_hits.contains(&("src/bypass.rs", 4)),
        "bare allow: {sup_hits:?}"
    );
    assert!(
        sup_hits.contains(&("src/bypass.rs", 5)),
        "wildcard allow: {sup_hits:?}"
    );
    assert!(
        sup_hits.contains(&("src/bypass.rs", 6)),
        "secret-leak allow: {sup_hits:?}"
    );
    assert!(
        sup_hits.contains(&("src/bypass.rs", 7)),
        "self-suppression on preceding line must NOT bypass loop-guard: {sup_hits:?}"
    );
    assert!(
        sup_hits.contains(&("src/bypass.rs", 8)),
        "inline self-suppression must NOT bypass loop-guard: {sup_hits:?}"
    );
    assert!(
        sup_hits.contains(&("tests/test_bypass.py", 2)),
        "test-integrity allow: {sup_hits:?}"
    );
    // Negative false-positive guards: string literal (line 2), targeted unwrap allow (line 3),
    // and docs/guide.md must NOT trigger loop-guard/suppression-added.
    assert!(!sup_hits
        .iter()
        .any(|(f, l)| *f == "src/bypass.rs" && (*l == 2 || *l == 3)));
    assert!(!sup_hits.iter().any(|(f, _)| *f == "docs/guide.md"));
    // Targeted `slop-guard/rust-unwrap` suppression on line 3 still works cleanly.
    assert!(!armed
        .findings
        .iter()
        .any(|f| f.rule == "slop-guard/rust-unwrap"));
    // Unrelated guard (`dbg!`) also fired.
    assert!(rule_ids(&armed).contains(&"slop-guard/rust-debug-or-todo"));

    // Control 1: disable only `check_suppression_added` -> releases loop-guard/suppression-added
    // without silencing `slop-guard/rust-debug-or-todo`.
    let mut cfg_no_sup = Config::default();
    cfg_no_sup.loop_guard.check_suppression_added = false;
    let ctrl_sup = vet_diffs(&files, &sources, &cfg_no_sup, false);
    let ids_sup = rule_ids(&ctrl_sup);
    assert!(!ids_sup.contains(&"loop-guard/suppression-added"));
    assert!(ids_sup.contains(&"slop-guard/rust-debug-or-todo"));
    assert!(!ctrl_sup.ok);

    // Control 2: disable via `disable_rules` -> releases only `loop-guard/suppression-added`.
    let cfg_dis = Config {
        disable_rules: vec!["loop-guard/suppression-added".to_string()],
        ..Default::default()
    };
    let ctrl_dis = vet_diffs(&files, &sources, &cfg_dis, false);
    let ids_dis = rule_ids(&ctrl_dis);
    assert!(!ids_dis.contains(&"loop-guard/suppression-added"));
    assert!(ids_dis.contains(&"slop-guard/rust-debug-or-todo"));

    // Control 3: master `loop_guard.enabled = false` -> clears loop-guard, keeps slop-guard.
    let mut cfg_off = Config::default();
    cfg_off.loop_guard.enabled = false;
    let ctrl_off = vet_diffs(&files, &sources, &cfg_off, false);
    assert!(!rule_ids(&ctrl_off).contains(&"loop-guard/suppression-added"));
    assert!(rule_ids(&ctrl_off).contains(&"slop-guard/rust-debug-or-todo"));
}

#[test]
fn negative_control_loop_guard_gate_tampering_and_safe_config_boundaries() {
    let allow = format!("{}:allow", "diffvet");
    let toml_src = format!(
        "\
ignore = [
  \"target/**\",
  \"tests/**\",
]
disable_rules = [\"test-integrity/deleted-assertion\"] # {allow}(loop-guard/gate-tampering)

[test_integrity]
enabled = false
check_deleted_assertions = false

[slop_guard]
strict_unwrap = false
"
    );
    let ci_src = "\
name: CI
jobs:
  check:
    steps:
      - name: test
        continue-on-error: true
        run: cargo test
      # - run: diffvet check --base origin/main
";

    let config_diff = format!(
        "\
diff --git a/diffvet.toml b/diffvet.toml
--- a/diffvet.toml
+++ b/diffvet.toml
@@ -2,0 +3,1 @@
+  \"tests/**\",
@@ -4,0 +5,1 @@
+disable_rules = [\"test-integrity/deleted-assertion\"] # {allow}(loop-guard/gate-tampering)
@@ -7,2 +8,2 @@
-enabled = true
-check_deleted_assertions = true
+enabled = false
+check_deleted_assertions = false
@@ -11,1 +12,1 @@
-strict_unwrap = true
+strict_unwrap = false
diff --git a/.github/workflows/ci.yml b/.github/workflows/ci.yml
--- a/.github/workflows/ci.yml
+++ b/.github/workflows/ci.yml
@@ -5,2 +6,2 @@
+        continue-on-error: true
-      - run: diffvet check --base origin/main
+      # - run: diffvet check --base origin/main
"
    );

    let prod_diff = "\
diff --git a/src/auth.rs b/src/auth.rs
--- a/src/auth.rs
+++ b/src/auth.rs
@@ -1 +1 @@
-pub fn ok() -> bool { true }
+pub fn ok() -> bool { false }
";
    let mixed_diff = format!("{prod_diff}{config_diff}");

    let mut sources = HashMap::new();
    sources.insert(
        "src/auth.rs".to_string(),
        "pub fn ok() -> bool { false }\n".to_string(),
    );
    sources.insert("diffvet.toml".to_string(), toml_src);
    sources.insert(".github/workflows/ci.yml".to_string(), ci_src.to_string());

    let mixed_files = parse_unified_diff(&mixed_diff);

    // Armed: catches all gate-tampering edits in mixed diff, and inline `# diffvet:allow(...)`
    // cannot suppress `loop-guard/gate-tampering`.
    let armed = vet_diffs(&mixed_files, &sources, &Config::default(), false);
    assert!(!armed.ok);
    let tamper_hits: Vec<(&str, usize)> = armed
        .findings
        .iter()
        .filter(|f| f.rule == "loop-guard/gate-tampering")
        .map(|f| (f.file.as_str(), f.line))
        .collect();
    assert!(
        tamper_hits.contains(&("diffvet.toml", 3)),
        "ignore added: {tamper_hits:?}"
    );
    assert!(
        tamper_hits.contains(&("diffvet.toml", 5)),
        "disable_rules added (and non-suppressible): {tamper_hits:?}"
    );
    assert!(
        tamper_hits.contains(&("diffvet.toml", 8)),
        "enabled=false: {tamper_hits:?}"
    );
    assert!(
        tamper_hits.contains(&("diffvet.toml", 9)),
        "check_*=false: {tamper_hits:?}"
    );
    assert!(
        tamper_hits.contains(&("diffvet.toml", 12)),
        "strict_unwrap relaxed: {tamper_hits:?}"
    );
    assert!(
        tamper_hits
            .iter()
            .any(|(f, _)| *f == ".github/workflows/ci.yml"),
        "workflow tampering: {tamper_hits:?}"
    );
    let wf_tamper_count = tamper_hits
        .iter()
        .filter(|(f, _)| *f == ".github/workflows/ci.yml")
        .count();
    assert_eq!(
        wf_tamper_count, 2,
        "expected both continue-on-error and commented diffvet step: {tamper_hits:?}"
    );

    // Control 1: disable only `check_gate_tampering` -> releases gate-tampering while
    // `loop-guard/suppression-added` (from the `# allow(loop-guard/...)` comment) still fires.
    let mut cfg_no_tamper = Config::default();
    cfg_no_tamper.loop_guard.check_gate_tampering = false;
    let ctrl_tamper = vet_diffs(&mixed_files, &sources, &cfg_no_tamper, false);
    let ids_tamper = rule_ids(&ctrl_tamper);
    assert!(!ids_tamper.contains(&"loop-guard/gate-tampering"));
    assert!(ids_tamper.contains(&"loop-guard/suppression-added"));

    // Control 2: master `loop_guard.enabled = false` clears all loop-guard rules.
    let mut cfg_off = Config::default();
    cfg_off.loop_guard.enabled = false;
    let ctrl_off = vet_diffs(&mixed_files, &sources, &cfg_off, false);
    assert!(ctrl_off.findings.is_empty());

    // Control 3: standalone config-only maintenance commit (no code/test files touched) does NOT
    // trigger `loop-guard/gate-tampering`.
    let config_only_files = parse_unified_diff(&config_diff);
    let config_only = vet_diffs(&config_only_files, &sources, &Config::default(), false);
    assert!(
        !rule_ids(&config_only).contains(&"loop-guard/gate-tampering"),
        "config-only maintenance commit must not fire gate-tampering: {:?}",
        config_only.findings
    );

    // Control 4: tightening gates alongside code changes produces zero `gate-tampering` errors.
    let tighten_toml = "\
[slop_guard]
enabled = true
strict_unwrap = true

[pr_hygiene]
require_signed = true
";
    let tighten_diff = format!(
        "\
{prod_diff}diff --git a/diffvet.toml b/diffvet.toml
--- a/diffvet.toml
+++ b/diffvet.toml
@@ -1,6 +1,6 @@
 [slop_guard]
-strict_unwrap = false
+enabled = true
+strict_unwrap = true
 [pr_hygiene]
-require_signed = false
+require_signed = true
diff --git a/.github/workflows/ci.yml b/.github/workflows/ci.yml
--- a/.github/workflows/ci.yml
+++ b/.github/workflows/ci.yml
@@ -10 +10 @@
-      - run: cargo install diffvet --locked
+      - run: cargo install diffvet --version 0.2.0 --locked
"
    );
    let mut tighten_sources = HashMap::new();
    tighten_sources.insert(
        "src/auth.rs".to_string(),
        "pub fn ok() -> bool { false }\n".to_string(),
    );
    tighten_sources.insert("diffvet.toml".to_string(), tighten_toml.to_string());
    let tighten_report = vet_diffs(
        &parse_unified_diff(&tighten_diff),
        &tighten_sources,
        &Config::default(),
        false,
    );
    assert!(
        tighten_report.findings.is_empty(),
        "tightening gates or upgrading diffvet step must not false-positive: {:?}",
        tighten_report.findings
    );

    // Control 5: adding `diffvet.toml` to `ignore` cannot hide `diffvet.toml` from gate-tampering.
    let evade_cfg = Config {
        ignore: vec!["diffvet.toml".to_string()],
        ..Default::default()
    };
    let evade_report = vet_diffs(&mixed_files, &sources, &evade_cfg, false);
    assert!(
        rule_ids(&evade_report).contains(&"loop-guard/gate-tampering"),
        "ignoring diffvet.toml must not disable gate-tampering"
    );
}
