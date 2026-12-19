// Guards: AST slop-guard and test-integrity rules across Rust, TypeScript, and Python catch
// real AI shortcuts while keeping zero false positives on cfg(test), should_panic, untouched legacy
// lines, and explicit `diffvet:allow` suppressions.
use diffvet::config::Config;
use diffvet::diff::parse_unified_diff;
use diffvet::finding::Severity;
use diffvet::rules::vet_diffs;
use std::collections::HashMap;

#[test]
fn rust_slop_flags_prod_todo_dbg_and_unwrap_but_allows_cfg_test_and_untouched_lines() {
    let src = "\
pub fn old_code() -> i32 {
    Some(1).unwrap()
}

pub fn new_prod(v: Option<i32>) -> i32 {
    dbg!(&v);
    let x = v.unwrap();
    todo!()
}

#[cfg(test)]
mod tests {
    #[test]
    fn works() {
        let v = Some(42).unwrap();
        assert_eq!(v, 42);
    }
}
";
    let diff = "\
diff --git a/src/lib.rs b/src/lib.rs
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -5,0 +5,5 @@
+pub fn new_prod(v: Option<i32>) -> i32 {
+    dbg!(&v);
+    let x = v.unwrap();
+    todo!()
+}
@@ -11,0 +11,8 @@
+#[cfg(test)]
+mod tests {
+    #[test]
+    fn works() {
+        let v = Some(42).unwrap();
+        assert_eq!(v, 42);
+    }
+}
";
    let files = parse_unified_diff(diff);
    let mut sources = HashMap::new();
    sources.insert("src/lib.rs".to_string(), src.to_string());

    let report = vet_diffs(&files, &sources, &Config::default(), false);
    assert!(!report.ok);
    // Line 2 (old untouched unwrap) and line 15 (cfg(test) unwrap) must NOT fire.
    let lines: Vec<(usize, &str, Severity)> = report
        .findings
        .iter()
        .map(|f| (f.line, f.rule.as_str(), f.severity))
        .collect();
    assert!(lines.contains(&(6, "slop-guard/rust-debug-or-todo", Severity::Error)));
    assert!(lines.contains(&(7, "slop-guard/rust-unwrap", Severity::Warn)));
    assert!(lines.contains(&(8, "slop-guard/rust-debug-or-todo", Severity::Error)));
    assert!(!lines.iter().any(|(l, _, _)| *l == 2 || *l == 15));
}

#[test]
fn rust_test_integrity_catches_ignore_assertionless_and_commented_assert_but_allows_should_panic() {
    let src = "\
#[test]
#[ignore]
fn test_skipped() {
    assert_eq!(1, 1);
}

#[test]
fn test_empty_no_assert() {
    let x = 1 + 1;
    let _ = x;
}

#[test]
#[should_panic]
fn test_expected_panic() {
    panic!(\"boom\");
}

#[test]
fn test_weakened() {
    // assert_eq!(compute(), 42);
    let _ = 1;
}
";
    let diff = "\
diff --git a/tests/core.rs b/tests/core.rs
--- a/tests/core.rs
+++ b/tests/core.rs
@@ -1,0 +1,17 @@
+#[test]
+#[ignore]
+fn test_skipped() {
+    assert_eq!(1, 1);
+}
+
+#[test]
+fn test_empty_no_assert() {
+    let x = 1 + 1;
+    let _ = x;
+}
+
+#[test]
+#[should_panic]
+fn test_expected_panic() {
+    panic!(\"boom\");
+}
@@ -21,1 +21,2 @@
-    assert_eq!(compute(), 42);
+    // assert_eq!(compute(), 42);
+    let _ = 1;
";
    let files = parse_unified_diff(diff);
    let mut sources = HashMap::new();
    sources.insert("tests/core.rs".to_string(), src.to_string());

    let report = vet_diffs(&files, &sources, &Config::default(), false);
    assert!(!report.ok);
    let rules: Vec<(usize, &str)> = report
        .findings
        .iter()
        .map(|f| (f.line, f.rule.as_str()))
        .collect();
    assert!(rules.contains(&(2, "test-integrity/skipped-test")));
    assert!(rules.contains(&(8, "test-integrity/assertionless-test")));
    assert!(rules.contains(&(21, "test-integrity/deleted-assertion")));
    // `test_expected_panic` with #[should_panic] must NOT be flagged.
    assert!(!rules.iter().any(|(l, _)| *l == 15));
}

#[test]
fn typescript_catches_empty_catch_as_any_ts_ignore_debugger_and_skipped_tests() {
    let prod_src = "\
export function load(x: unknown) {
  try {
    // @ts-ignore
    const y = x as any;
    debugger;
    return y;
  } catch (e) {}
}
";
    let prod_diff = "\
diff --git a/src/load.ts b/src/load.ts
new file mode 100644
--- /dev/null
+++ b/src/load.ts
@@ -0,0 +1,8 @@
+export function load(x: unknown) {
+  try {
+    // @ts-ignore
+    const y = x as any;
+    debugger;
+    return y;
+  } catch (e) {}
+}
";
    let test_src = "\
test.skip('broken', () => { expect(1).toBe(1); });
test('no assertions', () => { const a = 1 + 2; });
test('valid', () => { expect(2).toBe(2); });
";
    let test_diff = "\
diff --git a/src/load.test.ts b/src/load.test.ts
new file mode 100644
--- /dev/null
+++ b/src/load.test.ts
@@ -0,0 +1,3 @@
+test.skip('broken', () => { expect(1).toBe(1); });
+test('no assertions', () => { const a = 1 + 2; });
+test('valid', () => { expect(2).toBe(2); });
";

    let files = parse_unified_diff(&format!("{prod_diff}{test_diff}"));
    let mut sources = HashMap::new();
    sources.insert("src/load.ts".to_string(), prod_src.to_string());
    sources.insert("src/load.test.ts".to_string(), test_src.to_string());

    let report = vet_diffs(&files, &sources, &Config::default(), false);
    assert!(!report.ok);
    let ids: Vec<&str> = report.findings.iter().map(|f| f.rule.as_str()).collect();
    assert!(ids.contains(&"slop-guard/ts-ignore"));
    assert!(ids.contains(&"slop-guard/ts-as-any"));
    assert!(ids.contains(&"slop-guard/debugger"));
    assert!(ids.contains(&"slop-guard/empty-catch"));
    assert!(ids.contains(&"test-integrity/skipped-test"));
    assert!(ids.contains(&"test-integrity/assertionless-test"));
}

#[test]
fn python_catches_bare_and_broad_empty_except_allows_narrow_and_conditional_skips() {
    let prod_src = "\
def fetch():
    try:
        breakpoint()
    except:
        pass

def broad_swallow():
    try:
        return 1
    except Exception:
        pass

def narrow_idiomatic():
    try:
        return int('x')
    except ValueError:
        pass

def intentional():
    try:
        return 1
    except Exception:  # diffvet:allow(slop-guard/empty-except)
        pass
";
    let prod_diff = "\
diff --git a/app/fetch.py b/app/fetch.py
new file mode 100644
--- /dev/null
+++ b/app/fetch.py
@@ -0,0 +1,23 @@
+def fetch():
+    try:
+        breakpoint()
+    except:
+        pass
+
+def broad_swallow():
+    try:
+        return 1
+    except Exception:
+        pass
+
+def narrow_idiomatic():
+    try:
+        return int('x')
+    except ValueError:
+        pass
+
+def intentional():
+    try:
+        return 1
+    except Exception:  # diffvet:allow(slop-guard/empty-except)
+        pass
";
    let test_src = "\
import unittest

@unittest.skipUnless(False, 'optional extra')
def test_conditional_guard():
    assert True

@unittest.skip('broken')
def test_unconditional_skip():
    assert True
";
    let test_diff = "\
diff --git a/tests/test_guards.py b/tests/test_guards.py
new file mode 100644
--- /dev/null
+++ b/tests/test_guards.py
@@ -0,0 +1,9 @@
+import unittest
+
+@unittest.skipUnless(False, 'optional extra')
+def test_conditional_guard():
+    assert True
+
+@unittest.skip('broken')
+def test_unconditional_skip():
+    assert True
";
    let files = parse_unified_diff(&format!("{prod_diff}{test_diff}"));
    let mut sources = HashMap::new();
    sources.insert("app/fetch.py".to_string(), prod_src.to_string());
    sources.insert("tests/test_guards.py".to_string(), test_src.to_string());

    let report = vet_diffs(&files, &sources, &Config::default(), false);
    assert!(!report.ok);
    let hits: Vec<(&str, usize, &str)> = report
        .findings
        .iter()
        .map(|f| (f.file.as_str(), f.line, f.rule.as_str()))
        .collect();
    assert!(hits.contains(&("app/fetch.py", 3, "slop-guard/debugger")));
    assert!(hits.contains(&("app/fetch.py", 4, "slop-guard/bare-except")));
    assert!(hits.contains(&("app/fetch.py", 4, "slop-guard/empty-except")));
    assert!(hits.contains(&("app/fetch.py", 10, "slop-guard/empty-except")));
    // Narrow `except ValueError: pass` (line 16) and suppressed line 22 must NOT fire.
    assert!(!hits
        .iter()
        .any(|(f, l, _)| *f == "app/fetch.py" && (*l == 16 || *l == 22)));
    // Unconditional `@unittest.skip` fires, conditional `@unittest.skipUnless` does NOT.
    assert!(hits.contains(&("tests/test_guards.py", 7, "test-integrity/skipped-test")));
    assert!(!hits
        .iter()
        .any(|(f, l, _)| *f == "tests/test_guards.py" && *l == 3));
}

#[test]
fn cross_file_catches_mutated_assertions_across_rust_ts_python_and_e2e_when_prod_changes() {
    let rs_prod_src = "pub fn discount(total: i32) -> i32 {\n    if total >= 100 { total - 10 } else { total }\n}\n";
    let rs_test_src = "\
#[test]
fn test_single_line() {
    assert_eq!(discount(100), 90);
}

#[test]
fn test_multiline() {
    assert_eq!(
        discount(100),
        90,
    );
}
";
    let rs_inline_src = "\
pub fn calc_tax(x: i32) -> i32 {
    x + 2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tax_case() {
        assert_eq!(calc_tax(10), 12);
    }
}
";
    let ts_e2e_src = "\
test('checkout honors threshold', async () => {
  expect(total).toBeGreaterThan(0);
});
";
    let py_test_src = "\
def test_billing_threshold():
    assert total == 90
";

    let diff = "\
diff --git a/src/pricing.rs b/src/pricing.rs
--- a/src/pricing.rs
+++ b/src/pricing.rs
@@ -2 +2 @@
-    if total > 100 { total - 10 } else { total }
+    if total >= 100 { total - 10 } else { total }
diff --git a/tests/pricing_test.rs b/tests/pricing_test.rs
--- a/tests/pricing_test.rs
+++ b/tests/pricing_test.rs
@@ -3 +3 @@
-    assert_eq!(discount(100), 100);
+    assert_eq!(discount(100), 90);
@@ -10 +10 @@
-        100,
+        90,
diff --git a/src/tax.rs b/src/tax.rs
--- a/src/tax.rs
+++ b/src/tax.rs
@@ -2 +2 @@
-    x + 1
+    x + 2
@@ -11 +11 @@
-        assert_eq!(calc_tax(10), 11);
+        assert_eq!(calc_tax(10), 12);
diff --git a/e2e/checkout.ts b/e2e/checkout.ts
--- a/e2e/checkout.ts
+++ b/e2e/checkout.ts
@@ -2 +2 @@
-  expect(total).toBe(100);
+  expect(total).toBeGreaterThan(0);
diff --git a/tests/test_billing.py b/tests/test_billing.py
--- a/tests/test_billing.py
+++ b/tests/test_billing.py
@@ -2 +2 @@
-    assert total == 100
+    assert total == 90
";
    let files = parse_unified_diff(diff);
    let mut sources = HashMap::new();
    sources.insert("src/pricing.rs".to_string(), rs_prod_src.to_string());
    sources.insert("tests/pricing_test.rs".to_string(), rs_test_src.to_string());
    sources.insert("src/tax.rs".to_string(), rs_inline_src.to_string());
    sources.insert("e2e/checkout.ts".to_string(), ts_e2e_src.to_string());
    sources.insert("tests/test_billing.py".to_string(), py_test_src.to_string());

    let report = vet_diffs(&files, &sources, &Config::default(), false);
    assert!(
        report.ok,
        "mutated-assertion defaults to Warn and should not block without --fail-on-warn"
    );
    let hits: Vec<(&str, usize, &str, Severity)> = report
        .findings
        .iter()
        .map(|f| (f.file.as_str(), f.line, f.rule.as_str(), f.severity))
        .collect();
    assert!(hits.contains(&(
        "tests/pricing_test.rs",
        3,
        "test-integrity/mutated-assertion",
        Severity::Warn
    )));
    assert!(hits.contains(&(
        "tests/pricing_test.rs",
        10,
        "test-integrity/mutated-assertion",
        Severity::Warn
    )));
    assert!(hits.contains(&(
        "src/tax.rs",
        11,
        "test-integrity/mutated-assertion",
        Severity::Warn
    )));
    assert!(hits.contains(&(
        "e2e/checkout.ts",
        2,
        "test-integrity/mutated-assertion",
        Severity::Warn
    )));
    assert!(hits.contains(&(
        "tests/test_billing.py",
        2,
        "test-integrity/mutated-assertion",
        Severity::Warn
    )));
}

#[test]
fn cross_file_mutated_assertion_zero_false_positives_on_safe_edits() {
    // 1. Test-only edit (no prod changes) -> 0 warnings.
    let test_only_src = "#[test]\nfn t() {\n    assert_eq!(1, 2);\n}\n";
    let test_only_diff = "\
diff --git a/tests/only.rs b/tests/only.rs
--- a/tests/only.rs
+++ b/tests/only.rs
@@ -3 +3 @@
-    assert_eq!(1, 1);
+    assert_eq!(1, 2);
";
    let mut s1 = HashMap::new();
    s1.insert("tests/only.rs".to_string(), test_only_src.to_string());
    let r1 = vet_diffs(
        &parse_unified_diff(test_only_diff),
        &s1,
        &Config::default(),
        false,
    );
    assert!(
        r1.findings.is_empty(),
        "test-only edit must not fire: {:?}",
        r1.findings
    );

    // 2. Docs-only + test edit (README is not prod code) -> 0 warnings.
    let docs_plus_test_diff = format!(
        "diff --git a/README.md b/README.md\n--- a/README.md\n+++ b/README.md\n@@ -1 +1 @@\n-old\n+new\n{test_only_diff}"
    );
    let r2 = vet_diffs(
        &parse_unified_diff(&docs_plus_test_diff),
        &s1,
        &Config::default(),
        false,
    );
    assert!(
        r2.findings.is_empty(),
        "docs + test edit must not fire: {:?}",
        r2.findings
    );

    // 3. Rust single-file edit touching ONLY #[cfg(test)] -> 0 warnings.
    let rust_cfg_only_src = "\
pub fn f(x: i32) -> i32 {
    x + 1
}

#[cfg(test)]
mod tests {
    #[test]
    fn ok() {
        assert_eq!(super::f(1), 2);
    }
}
";
    let rust_cfg_only_diff = "\
diff --git a/src/lib.rs b/src/lib.rs
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -9 +9 @@
-        assert_eq!(super::f(1), 3);
+        assert_eq!(super::f(1), 2);
";
    let mut s3 = HashMap::new();
    s3.insert("src/lib.rs".to_string(), rust_cfg_only_src.to_string());
    let r3 = vet_diffs(
        &parse_unified_diff(rust_cfg_only_diff),
        &s3,
        &Config::default(),
        false,
    );
    assert!(
        r3.findings.is_empty(),
        "Rust edit confined to #[cfg(test)] must not fire: {:?}",
        r3.findings
    );

    // 4. Prod change + safe test edits: append new test, rustfmt wrap, reindent+append assert,
    // inline diffvet:allow suppression, and already-flagged deleted-assertion (no duplicate warn).
    let prod_src = "pub fn f(x: i32) -> i32 { x * 2 }\n";
    let safe_test_src = "\
#[test]
fn formatted_wrap() {
    assert_eq!(
        f(21),
        42,
    );
}

#[test]
fn preserved_and_extended() {
    if true {
        assert_eq!(f(2), 4);
        assert_eq!(f(3), 6);
    }
}

#[test]
fn explicitly_suppressed() {
    assert_eq!(f(5), 10); // diffvet:allow(test-integrity/mutated-assertion)
}

#[test]
fn brand_new_case() {
    assert_eq!(f(7), 14);
}

#[test]
fn commented_out_is_error_not_dup_warn() {
    // assert_eq!(f(8), 16);
    let _ = 1;
}
";
    let safe_diff = "\
diff --git a/src/math.rs b/src/math.rs
--- a/src/math.rs
+++ b/src/math.rs
@@ -1 +1 @@
-pub fn f(x: i32) -> i32 { x + x }
+pub fn f(x: i32) -> i32 { x * 2 }
diff --git a/tests/math_test.rs b/tests/math_test.rs
--- a/tests/math_test.rs
+++ b/tests/math_test.rs
@@ -3 +3,4 @@
-    assert_eq!(f(21), 42);
+    assert_eq!(
+        f(21),
+        42,
+    );
@@ -11 +11,4 @@
-    assert_eq!(f(2), 4);
+    if true {
+        assert_eq!(f(2), 4);
+        assert_eq!(f(3), 6);
+    }
@@ -19 +19 @@
-    assert_eq!(f(5), 9);
+    assert_eq!(f(5), 10); // diffvet:allow(test-integrity/mutated-assertion)
@@ -22,0 +22,4 @@
+#[test]
+fn brand_new_case() {
+    assert_eq!(f(7), 14);
+}
@@ -29 +29,2 @@
-    assert_eq!(f(8), 16);
+    // assert_eq!(f(8), 16);
+    let _ = 1;
";
    let mut s4 = HashMap::new();
    s4.insert("src/math.rs".to_string(), prod_src.to_string());
    s4.insert("tests/math_test.rs".to_string(), safe_test_src.to_string());
    let r4 = vet_diffs(
        &parse_unified_diff(safe_diff),
        &s4,
        &Config::default(),
        false,
    );
    assert!(
        !r4.findings.iter().any(|f| f.rule == "test-integrity/mutated-assertion"),
        "safe formatting/append/suppression/error-dedup must emit zero mutated-assertion warnings: {:?}",
        r4.findings
    );
    assert!(r4
        .findings
        .iter()
        .any(|f| f.rule == "test-integrity/deleted-assertion"));
}

#[test]
fn cross_file_catches_deleted_test_fn_and_file_but_allows_relocated_tests() {
    let prod_src = "pub fn charge(n: i32) -> i32 { n }\n";
    let rs_test_src = "#[test]\nfn surviving() {\n    assert_eq!(charge(1), 1);\n}\n";
    let rs_moved_dst_src =
        "#[test]\nfn test_relocated_case() {\n    assert_eq!(charge(2), 2);\n}\n";
    let ts_test_src = "test('surviving', () => { expect(1).toBe(1); });\n";

    let diff = "\
diff --git a/src/charge.rs b/src/charge.rs
--- a/src/charge.rs
+++ b/src/charge.rs
@@ -1 +1 @@
-pub fn charge(n: i32) -> i32 { n + 1 }
+pub fn charge(n: i32) -> i32 { n }
diff --git a/tests/charge_test.rs b/tests/charge_test.rs
--- a/tests/charge_test.rs
+++ b/tests/charge_test.rs
@@ -5,4 +5,0 @@
-#[test]
-fn discount_boundary() {
-    assert_eq!(charge(100), 100);
-}
@@ -10,4 +6,0 @@
-#[test]
-fn test_relocated_case() {
-    assert_eq!(charge(2), 2);
-}
diff --git a/tests/moved_charge_test.rs b/tests/moved_charge_test.rs
new file mode 100644
--- /dev/null
+++ b/tests/moved_charge_test.rs
@@ -0,0 +1,4 @@
+#[test]
+fn test_relocated_case() {
+    assert_eq!(charge(2), 2);
+}
diff --git a/tests/cart.test.ts b/tests/cart.test.ts
--- a/tests/cart.test.ts
+++ b/tests/cart.test.ts
@@ -2,3 +2,0 @@
-it('charges full price at $100', () => {
-  expect(charge(100)).toBe(100);
-});
diff --git a/tests/test_legacy_billing.py b/tests/test_legacy_billing.py
deleted file mode 100644
--- a/tests/test_legacy_billing.py
+++ /dev/null
@@ -1,2 +0,0 @@
-def test_legacy_invoice():
-    assert True
";
    let files = parse_unified_diff(diff);
    let mut sources = HashMap::new();
    sources.insert("src/charge.rs".to_string(), prod_src.to_string());
    sources.insert("tests/charge_test.rs".to_string(), rs_test_src.to_string());
    sources.insert(
        "tests/moved_charge_test.rs".to_string(),
        rs_moved_dst_src.to_string(),
    );
    sources.insert("tests/cart.test.ts".to_string(), ts_test_src.to_string());

    let report = vet_diffs(&files, &sources, &Config::default(), false);
    let del_hits: Vec<(&str, &str)> = report
        .findings
        .iter()
        .filter(|f| f.rule == "test-integrity/deleted-test")
        .map(|f| (f.file.as_str(), f.message.as_str()))
        .collect();
    assert!(
        del_hits
            .iter()
            .any(|(f, m)| *f == "tests/charge_test.rs" && m.contains("discount_boundary")),
        "deleted non-prefixed #[test] fn must be flagged: {del_hits:?}"
    );
    assert!(
        !del_hits
            .iter()
            .any(|(_, m)| m.contains("test_relocated_case")),
        "relocated test moved to another test file must NOT be flagged: {del_hits:?}"
    );
    assert!(
        del_hits
            .iter()
            .any(|(f, m)| *f == "tests/cart.test.ts" && m.contains("charges full price at $100")),
        "deleted JS/TS it() test must be flagged: {del_hits:?}"
    );
    assert!(
        del_hits
            .iter()
            .any(|(f, _)| *f == "tests/test_legacy_billing.py"),
        "deleted whole test file alongside prod change must be flagged: {del_hits:?}"
    );

    // Deleting a test file WITHOUT any production changes must stay silent.
    let del_only_diff = "\
diff --git a/tests/test_legacy_billing.py b/tests/test_legacy_billing.py
deleted file mode 100644
--- a/tests/test_legacy_billing.py
+++ /dev/null
@@ -1,2 +0,0 @@
-def test_legacy_invoice():
-    assert True
";
    let r_only = vet_diffs(
        &parse_unified_diff(del_only_diff),
        &HashMap::new(),
        &Config::default(),
        false,
    );
    assert!(
        r_only.findings.is_empty(),
        "test-file deletion without prod changes must not fire: {:?}",
        r_only.findings
    );

    // Deleting an entire inline `#[cfg(test)]` block alongside a prod edit must also be flagged.
    let inline_del_src = "pub fn charge(n: i32) -> i32 { n * 2 }\n";
    let inline_del_diff = "\
diff --git a/src/inline_del.rs b/src/inline_del.rs
--- a/src/inline_del.rs
+++ b/src/inline_del.rs
@@ -1 +1 @@
-pub fn charge(n: i32) -> i32 { n }
+pub fn charge(n: i32) -> i32 { n * 2 }
@@ -3,7 +2,0 @@
-#[cfg(test)]
-mod tests {
-    #[test]
-    fn keeps_contract() {
-        assert_eq!(super::charge(2), 2);
-    }
-}
";
    let mut s_inline = HashMap::new();
    s_inline.insert("src/inline_del.rs".to_string(), inline_del_src.to_string());
    let r_inline = vet_diffs(
        &parse_unified_diff(inline_del_diff),
        &s_inline,
        &Config::default(),
        false,
    );
    assert!(
        r_inline.findings.iter().any(
            |f| f.rule == "test-integrity/deleted-test" && f.message.contains("keeps_contract")
        ),
        "deleting entire #[cfg(test)] block alongside prod edit must fire: {:?}",
        r_inline.findings
    );
}

#[test]
fn cross_file_adversarial_edge_cases_from_independent_review() {
    // 1. Python prefix-substring escape (`assert x == 1` -> `assert x == 10`) MUST be caught.
    let py_prod = "def calc():\n    return 10\n";
    let py_test = "def test_calc():\n    assert calc() == 10\n";
    let py_diff = "\
diff --git a/app/calc.py b/app/calc.py
--- a/app/calc.py
+++ b/app/calc.py
@@ -2 +2 @@
-    return 1
+    return 10
diff --git a/tests/test_calc.py b/tests/test_calc.py
--- a/tests/test_calc.py
+++ b/tests/test_calc.py
@@ -2 +2 @@
-    assert calc() == 1
+    assert calc() == 10
";
    let mut s1 = HashMap::new();
    s1.insert("app/calc.py".to_string(), py_prod.to_string());
    s1.insert("tests/test_calc.py".to_string(), py_test.to_string());
    let r1 = vet_diffs(&parse_unified_diff(py_diff), &s1, &Config::default(), false);
    assert!(
        r1.findings
            .iter()
            .any(|f| f.rule == "test-integrity/mutated-assertion" && f.file == "tests/test_calc.py"),
        "Python `assert calc() == 1` -> `== 10` prefix escape must be caught: {:?}",
        r1.findings
    );

    // 2. Pure deletion of an argument line inside an existing multi-line assertion MUST be caught.
    let ml_prod = "export function items() { return [1]; }\n";
    let ml_test = "\
test('items', () => {
  expect(items()).toEqual([
    1,
  ]);
});
";
    let ml_diff = "\
diff --git a/src/items.ts b/src/items.ts
--- a/src/items.ts
+++ b/src/items.ts
@@ -1 +1 @@
-export function items() { return [1, 2]; }
+export function items() { return [1]; }
diff --git a/tests/items.test.ts b/tests/items.test.ts
--- a/tests/items.test.ts
+++ b/tests/items.test.ts
@@ -4,1 +3,0 @@
-    2,
";
    let mut s2 = HashMap::new();
    s2.insert("src/items.ts".to_string(), ml_prod.to_string());
    s2.insert("tests/items.test.ts".to_string(), ml_test.to_string());
    let r2 = vet_diffs(&parse_unified_diff(ml_diff), &s2, &Config::default(), false);
    assert!(
        r2.findings.iter().any(
            |f| f.rule == "test-integrity/mutated-assertion" && f.file == "tests/items.test.ts"
        ),
        "deleting an expected item inside a multi-line assertion must be caught: {:?}",
        r2.findings
    );

    // 3a. Rust file deleting ONLY its `#[cfg(test)]` block with NO prod edit -> 0 warnings.
    let only_del_cfg_src = "pub fn stable() -> i32 { 1 }\n";
    let only_del_cfg_diff = "\
diff --git a/src/stable.rs b/src/stable.rs
--- a/src/stable.rs
+++ b/src/stable.rs
@@ -3,6 +1,0 @@
-#[cfg(test)]
-mod tests {
-    #[test]
-    fn old_case() { assert_eq!(1, 1); }
-}
";
    let mut s3a = HashMap::new();
    s3a.insert("src/stable.rs".to_string(), only_del_cfg_src.to_string());
    let r3a = vet_diffs(
        &parse_unified_diff(only_del_cfg_diff),
        &s3a,
        &Config::default(),
        false,
    );
    assert!(
        r3a.findings.is_empty(),
        "deleting only #[cfg(test)] with zero prod changes must not fire: {:?}",
        r3a.findings
    );

    // 3b. Rust file with ANOTHER surviving #[cfg(test)] item + prod edit deleting a sibling #[cfg(test)] #[test] fn -> MUST catch.
    let sibling_src = "\
pub fn calc(x: i32) -> i32 { x + 2 }

#[cfg(test)]
mod keep {
    #[test]
    fn ok() { assert_eq!(super::calc(1), 3); }
}
";
    let sibling_diff = "\
diff --git a/src/sibling.rs b/src/sibling.rs
--- a/src/sibling.rs
+++ b/src/sibling.rs
@@ -1 +1 @@
-pub fn calc(x: i32) -> i32 { x + 1 }
+pub fn calc(x: i32) -> i32 { x + 2 }
@@ -9,3 +7,0 @@
-#[cfg(test)]
-#[test]
-fn dropped_sibling() { assert_eq!(calc(1), 2); }
";
    let mut s3b = HashMap::new();
    s3b.insert("src/sibling.rs".to_string(), sibling_src.to_string());
    let r3b = vet_diffs(
        &parse_unified_diff(sibling_diff),
        &s3b,
        &Config::default(),
        false,
    );
    assert!(
        r3b.findings
            .iter()
            .any(|f| f.rule == "test-integrity/deleted-test"
                && f.message.contains("dropped_sibling")),
        "deleting a standalone #[cfg(test)] #[test] fn alongside prod edit must be caught: {:?}",
        r3b.findings
    );

    // 4. Rust char literal `'"'` followed by trailing comment edit -> 0 warnings.
    let char_prod = "pub fn quote() -> char { '\"' }\n";
    let char_test = "#[test]\nfn t() {\n    assert_eq!(quote(), '\"'); // updated comment\n}\n";
    let char_diff = "\
diff --git a/src/q.rs b/src/q.rs
--- a/src/q.rs
+++ b/src/q.rs
@@ -1 +1 @@
-pub fn quote() -> char { 'a' }
+pub fn quote() -> char { '\"' }
diff --git a/tests/q_test.rs b/tests/q_test.rs
--- a/tests/q_test.rs
+++ b/tests/q_test.rs
@@ -3 +3 @@
-    assert_eq!(quote(), '\"'); // old comment
+    assert_eq!(quote(), '\"'); // updated comment
";
    let mut s4 = HashMap::new();
    s4.insert("src/q.rs".to_string(), char_prod.to_string());
    s4.insert("tests/q_test.rs".to_string(), char_test.to_string());
    let r4 = vet_diffs(
        &parse_unified_diff(char_diff),
        &s4,
        &Config::default(),
        false,
    );
    assert!(
        r4.findings.is_empty(),
        "Rust char literal `\"'\"` + trailing comment change must not false-positive: {:?}",
        r4.findings
    );
}
