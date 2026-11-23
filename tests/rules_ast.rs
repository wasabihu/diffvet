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
