// Guards: end-to-end CLI execution against a real temporary git repository (init, rules,
// check --staged, check --base, --format agent JSON output, exit codes 0 vs 1, and --require-signed).
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_diffvet")
}

fn clean_diffvet_cmd() -> Command {
    let mut cmd = Command::new(bin());
    for var in diffvet::agent::KNOWN_AGENT_ENV_VARS {
        cmd.env_remove(var);
    }
    cmd.env_remove("TERM_PROGRAM");
    cmd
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
        .expect("git should execute");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn e2e_cli_passes_clean_diff_and_fails_on_slop_with_agent_json() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path();

    git(root, &["init", "-b", "main"]);
    git(root, &["config", "commit.gpgsign", "false"]);
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("src/lib.rs"),
        "pub fn add(a: i32, b: i32) -> i32 { a + b }\n",
    )
    .unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial"]);

    // 1. Clean staged edit -> exit 0
    fs::write(
        root.join("src/lib.rs"),
        "pub fn add(a: i32, b: i32) -> i32 { a + b }\npub fn sub(a: i32, b: i32) -> i32 { a - b }\n",
    )
    .unwrap();
    git(root, &["add", "src/lib.rs"]);

    let ok_out = clean_diffvet_cmd()
        .args(["check", "--repo", root.to_str().unwrap(), "--staged"])
        .output()
        .unwrap();
    assert!(
        ok_out.status.success(),
        "clean diff failed: {}",
        String::from_utf8_lossy(&ok_out.stdout)
    );
    assert!(String::from_utf8_lossy(&ok_out.stdout).contains("diffvet: PASS"));

    // 2. Introduce `todo!()` + hardcoded local path -> exit 1 with compact agent JSON
    let sample_path = format!("/{}/jdeveloper/secret.txt", "Users");
    fs::write(
        root.join("src/lib.rs"),
        format!("pub fn add(a: i32, b: i32) -> i32 {{\n    let _p = \"{sample_path}\";\n    todo!()\n}}\n"),
    )
    .unwrap();
    git(root, &["add", "src/lib.rs"]);

    let fail_out = Command::new(bin())
        .args([
            "check",
            "--repo",
            root.to_str().unwrap(),
            "--staged",
            "--format",
            "agent",
        ])
        .output()
        .unwrap();
    assert_eq!(fail_out.status.code(), Some(1));
    let json: serde_json::Value =
        serde_json::from_slice(&fail_out.stdout).expect("valid agent JSON");
    assert_eq!(json["ok"], false);
    assert_eq!(json["errors"], 2);

    // 3. Unsigned commit check fails when `--require-signed` is passed
    let sig_out = Command::new(bin())
        .args([
            "check",
            "--repo",
            root.to_str().unwrap(),
            "--require-signed",
            "--format",
            "agent",
        ])
        .output()
        .unwrap();
    assert_eq!(sig_out.status.code(), Some(1));
    let sig_json: serde_json::Value = serde_json::from_slice(&sig_out.stdout).unwrap();
    let rules: Vec<&str> = sig_json["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["rule"].as_str())
        .collect();
    assert!(rules.contains(&"pr-hygiene/unsigned-commit"));

    // 4. `diffvet init` and `diffvet rules` work cleanly
    let init_out = Command::new(bin())
        .args([
            "init",
            "--path",
            root.join("diffvet.toml").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(init_out.status.success());
    assert!(root.join("diffvet.toml").is_file());

    let rules_out = Command::new(bin()).arg("rules").output().unwrap();
    assert!(rules_out.status.success());
    assert!(String::from_utf8_lossy(&rules_out.stdout).contains("test-integrity/deleted-assertion"));

    // 5. Empty --base must fail fast with exit code 2 instead of silently checking 0 files
    let empty_base = Command::new(bin())
        .args(["check", "--repo", root.to_str().unwrap(), "--base", ""])
        .output()
        .unwrap();
    assert_eq!(empty_base.status.code(), Some(2));
}

#[test]
fn e2e_cli_auto_format_switches_for_agent_env_and_respects_explicit_override() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path();

    git(root, &["init", "-b", "main"]);
    git(root, &["config", "commit.gpgsign", "false"]);
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("src/lib.rs"),
        "pub fn add(a: i32, b: i32) -> i32 { a + b }\n",
    )
    .unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial"]);

    fs::write(
        root.join("src/lib.rs"),
        "pub fn add(a: i32, b: i32) -> i32 { a + b }\npub fn mul(a: i32, b: i32) -> i32 { a * b }\n",
    )
    .unwrap();
    git(root, &["add", "src/lib.rs"]);
    let repo_str = root.to_str().unwrap();

    // 1. Clean environment without --format -> human output
    let human_default = clean_diffvet_cmd()
        .args(["check", "--repo", repo_str, "--staged"])
        .output()
        .unwrap();
    assert!(human_default.status.success());
    assert!(String::from_utf8_lossy(&human_default.stdout).contains("diffvet: PASS"));

    // 2. AI_AGENT standard env without --format -> compact single-line agent JSON
    let ai_agent_out = clean_diffvet_cmd()
        .env("AI_AGENT", "custom-agent")
        .args(["check", "--repo", repo_str, "--staged"])
        .output()
        .unwrap();
    assert!(ai_agent_out.status.success());
    let ai_agent_stdout = String::from_utf8_lossy(&ai_agent_out.stdout);
    assert_eq!(ai_agent_stdout.lines().count(), 1);
    let json: serde_json::Value =
        serde_json::from_slice(&ai_agent_out.stdout).expect("AI_AGENT should emit compact JSON");
    assert_eq!(json["ok"], true);

    // 3. Explicit agent env (ANTIGRAVITY_AGENT) without --format -> compact JSON
    let antigravity_out = clean_diffvet_cmd()
        .env("ANTIGRAVITY_AGENT", "1")
        .args(["check", "--repo", repo_str, "--staged"])
        .output()
        .unwrap();
    assert!(antigravity_out.status.success());
    let antigravity_json: serde_json::Value = serde_json::from_slice(&antigravity_out.stdout)
        .expect("ANTIGRAVITY_AGENT should emit JSON");
    assert_eq!(antigravity_json["ok"], true);

    // 4. Explicit --format human overrides agent environment detection
    let override_out = clean_diffvet_cmd()
        .env("CLAUDECODE", "1")
        .args(["check", "--repo", repo_str, "--staged", "--format", "human"])
        .output()
        .unwrap();
    assert!(override_out.status.success());
    assert!(String::from_utf8_lossy(&override_out.stdout).contains("diffvet: PASS"));

    // 5. Piped stdout (!is_tty) with CURSOR_TRACE_ID triggers auto compact JSON
    let cursor_out = clean_diffvet_cmd()
        .env("CURSOR_TRACE_ID", "trace-xyz")
        .args(["check", "--repo", repo_str, "--staged"])
        .output()
        .unwrap();
    assert!(cursor_out.status.success());
    let cursor_json: serde_json::Value =
        serde_json::from_slice(&cursor_out.stdout).expect("piped CURSOR_TRACE_ID should emit JSON");
    assert_eq!(cursor_json["ok"], true);
}
