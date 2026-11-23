// Guards: comprehensive boundary, adversarial, and CLI option tests covering unborn repos,
// non-ASCII/space paths, syntax-broken files, cfg(all(test, ...)), JS/TS `.only`, all secret
// families, config ignore/disable_rules, --fail-on-warn, --diff-file, --format json, non-git dirs,
// invalid TOML, and init --force behavior.
use diffvet::config::Config;
use diffvet::diff::parse_unified_diff;
use diffvet::rules::vet_diffs;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_diffvet")
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Tester")
        .env("GIT_AUTHOR_EMAIL", "tester@example.com")
        .env("GIT_COMMITTER_NAME", "Tester")
        .env("GIT_COMMITTER_EMAIL", "tester@example.com")
        .output()
        .expect("git should run");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn handles_unborn_repo_and_non_ascii_spaced_paths() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    git(root, &["init", "-b", "main"]);
    fs::create_dir_all(root.join("src")).unwrap();
    let py_file = root.join("src/中文 工具.py");
    fs::write(
        &py_file,
        "def run():\n    try:\n        return 1\n    except Exception:\n        pass\n",
    )
    .unwrap();
    git(root, &["add", "."]);

    // Working-tree check on an unborn repo (no HEAD yet) must fall back to staged and catch slop.
    let out = Command::new(bin())
        .args([
            "check",
            "--repo",
            root.to_str().unwrap(),
            "--format",
            "agent",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["ok"], false);
    assert_eq!(json["findings"][0]["file"], "src/中文 工具.py");
    assert_eq!(json["findings"][0]["rule"], "slop-guard/empty-except");
}

#[test]
fn never_panics_on_syntax_broken_source_files() {
    let broken_rs = "pub fn incomplete(a: i32 {\n    todo!(\n";
    let broken_ts = "export function bad( { try { const x = y as any; } catch (e) {} ";
    let broken_py = "def bad(:\n    breakpoint()\n";
    let diff = "\
diff --git a/src/broken.rs b/src/broken.rs
new file mode 100644
--- /dev/null
+++ b/src/broken.rs
@@ -0,0 +1,2 @@
+pub fn incomplete(a: i32 {
+    todo!(
diff --git a/src/broken.ts b/src/broken.ts
new file mode 100644
--- /dev/null
+++ b/src/broken.ts
@@ -0,0 +1 @@
+export function bad( { try { const x = y as any; } catch (e) {} 
diff --git a/src/broken.py b/src/broken.py
new file mode 100644
--- /dev/null
+++ b/src/broken.py
@@ -0,0 +1,2 @@
+def bad(:
+    breakpoint()
";
    let mut sources = HashMap::new();
    sources.insert("src/broken.rs".to_string(), broken_rs.to_string());
    sources.insert("src/broken.ts".to_string(), broken_ts.to_string());
    sources.insert("src/broken.py".to_string(), broken_py.to_string());

    let report = vet_diffs(
        &parse_unified_diff(diff),
        &sources,
        &Config::default(),
        false,
    );
    assert_eq!(report.files_checked, 3);
    // Must not panic, and still detects valid subtrees like `breakpoint()`.
    assert!(report
        .findings
        .iter()
        .any(|f| f.file == "src/broken.py" && f.rule == "slop-guard/debugger"));
}

#[test]
fn rust_cfg_all_test_exempts_unwrap_and_js_only_tests_are_blocked() {
    let rs_src = "\
#[cfg(all(unix, test))]
mod unix_tests {
    #[test]
    fn ok() {
        let v = Some(7).unwrap();
        assert_eq!(v, 7);
    }
}
";
    let ts_test = "\
it.only('focused', () => { expect(1).toBe(1); });
fdescribe('suite', () => { test('ok', () => { expect(2).toBe(2); }); });
";
    let diff = "\
diff --git a/src/platform.rs b/src/platform.rs
new file mode 100644
--- /dev/null
+++ b/src/platform.rs
@@ -0,0 +1,8 @@
+#[cfg(all(unix, test))]
+mod unix_tests {
+    #[test]
+    fn ok() {
+        let v = Some(7).unwrap();
+        assert_eq!(v, 7);
+    }
+}
diff --git a/src/ui.spec.tsx b/src/ui.spec.tsx
new file mode 100644
--- /dev/null
+++ b/src/ui.spec.tsx
@@ -0,0 +1,2 @@
+it.only('focused', () => { expect(1).toBe(1); });
+fdescribe('suite', () => { test('ok', () => { expect(2).toBe(2); }); });
";
    let mut sources = HashMap::new();
    sources.insert("src/platform.rs".to_string(), rs_src.to_string());
    sources.insert("src/ui.spec.tsx".to_string(), ts_test.to_string());

    let report = vet_diffs(
        &parse_unified_diff(diff),
        &sources,
        &Config::default(),
        false,
    );
    assert!(!report.findings.iter().any(|f| f.file == "src/platform.rs"));
    let ts_hits: Vec<usize> = report
        .findings
        .iter()
        .filter(|f| f.file == "src/ui.spec.tsx" && f.rule == "test-integrity/skipped-test")
        .map(|f| f.line)
        .collect();
    assert_eq!(ts_hits, vec![1, 2]);
}

#[test]
fn detects_all_supported_secret_families_and_respects_ignore_and_disable_rules() {
    let gh = format!("{}_{}", "ghp", "A".repeat(36));
    let pat = format!("{}_{}", "github_pat", "B".repeat(30));
    let oai = format!("{}-{}", "sk-proj", "C".repeat(32));
    let aws = format!("{}{}", "AKIA", "0123456789ABCDEF");
    let slk = format!("{}-{}", "xoxb", "123456789012-abcdefghij");
    let pem = format!("-----{} RSA PRIVATE KEY-----", "BEGIN");

    let diff = format!(
        "\
diff --git a/src/secrets.env.example b/src/secrets.env.example
new file mode 100644
--- /dev/null
+++ b/src/secrets.env.example
@@ -0,0 +1,6 @@
+A={gh}
+B={pat}
+C={oai}
+D={aws}
+E={slk}
+F={pem}
diff --git a/vendor/third_party.py b/vendor/third_party.py
new file mode 100644
--- /dev/null
+++ b/vendor/third_party.py
@@ -0,0 +1 @@
+A={gh}
"
    );

    let cfg = Config {
        ignore: vec!["vendor/**".to_string()],
        ..Default::default()
    };
    let report = vet_diffs(&parse_unified_diff(&diff), &HashMap::new(), &cfg, false);
    assert_eq!(report.files_checked, 1);
    assert_eq!(report.errors, 6);
    assert!(report
        .findings
        .iter()
        .all(|f| f.rule == "pr-hygiene/secret-leak"));

    // Disabling the entire `pr-hygiene` group suppresses all 6 cleanly.
    let cfg_off = Config {
        ignore: vec!["vendor/**".to_string()],
        disable_rules: vec!["pr-hygiene".to_string()],
        ..Default::default()
    };
    let report_off = vet_diffs(&parse_unified_diff(&diff), &HashMap::new(), &cfg_off, false);
    assert!(report_off.ok);
    assert_eq!(report_off.findings.len(), 0);
}

#[test]
fn cli_flags_fail_on_warn_diff_file_format_json_init_force_and_error_exits() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    // 1. Non-git dir exits 2 gracefully.
    let non_git = Command::new(bin())
        .args(["check", "--repo", root.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(non_git.status.code(), Some(2));

    // 2. `init` creates config, refuses overwrite without --force, overwrites with --force.
    let cfg_path = root.join("diffvet.toml");
    assert!(Command::new(bin())
        .args(["init", "--path", cfg_path.to_str().unwrap()])
        .status()
        .unwrap()
        .success());
    assert_eq!(
        Command::new(bin())
            .args(["init", "--path", cfg_path.to_str().unwrap()])
            .status()
            .unwrap()
            .code(),
        Some(2)
    );
    assert!(Command::new(bin())
        .args(["init", "--path", cfg_path.to_str().unwrap(), "--force"])
        .status()
        .unwrap()
        .success());

    // 3. Invalid TOML exits 2 gracefully.
    let bad_cfg = root.join("bad.toml");
    fs::write(&bad_cfg, "not valid = [toml\n").unwrap();
    let diff_path = root.join("sample.diff");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("src/a.rs"),
        "pub fn f(x: Option<i32>) -> i32 { x.unwrap() }\n",
    )
    .unwrap();
    fs::write(
        &diff_path,
        "diff --git a/src/a.rs b/src/a.rs\nnew file mode 100644\n--- /dev/null\n+++ b/src/a.rs\n@@ -0,0 +1 @@\n+pub fn f(x: Option<i32>) -> i32 { x.unwrap() }\n",
    )
    .unwrap();
    assert_eq!(
        Command::new(bin())
            .args([
                "check",
                "--repo",
                root.to_str().unwrap(),
                "--diff-file",
                diff_path.to_str().unwrap(),
                "--config",
                bad_cfg.to_str().unwrap(),
            ])
            .status()
            .unwrap()
            .code(),
        Some(2)
    );

    // 4. --diff-file with warning passes normally, fails with --fail-on-warn, and outputs pretty --format json.
    let warn_ok = Command::new(bin())
        .args([
            "check",
            "--repo",
            root.to_str().unwrap(),
            "--diff-file",
            diff_path.to_str().unwrap(),
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert_eq!(warn_ok.status.code(), Some(0));
    let parsed: serde_json::Value = serde_json::from_slice(&warn_ok.stdout).unwrap();
    assert_eq!(parsed["ok"], true);
    assert_eq!(parsed["warnings"], 1);

    let warn_fail = Command::new(bin())
        .args([
            "check",
            "--repo",
            root.to_str().unwrap(),
            "--diff-file",
            diff_path.to_str().unwrap(),
            "--fail-on-warn",
        ])
        .output()
        .unwrap();
    assert_eq!(warn_fail.status.code(), Some(1));
}
