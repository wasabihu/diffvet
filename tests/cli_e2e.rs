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

#[test]
fn e2e_cli_max_findings_truncates_agent_json_and_keeps_errors_first() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path();

    git(root, &["init", "-b", "main"]);
    git(root, &["config", "commit.gpgsign", "false"]);
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/lib.rs"), "pub fn init() {}\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial"]);

    // Introduce 2 errors (`todo!()`, `dbg!()`) and 2 warnings (`.unwrap()`).
    fs::write(
        root.join("src/lib.rs"),
        "\
pub fn init(a: Option<i32>, b: Option<i32>) -> i32 {
    let x = a.unwrap();
    let y = b.unwrap();
    dbg!(x + y);
    todo!()
}
",
    )
    .unwrap();
    git(root, &["add", "src/lib.rs"]);
    let repo_str = root.to_str().unwrap();

    // Without --max-findings: all 4 findings returned, `truncated` key omitted for v0.1 compat.
    let full = clean_diffvet_cmd()
        .args(["check", "--repo", repo_str, "--staged", "--format", "agent"])
        .output()
        .unwrap();
    assert_eq!(full.status.code(), Some(1));
    let full_json: serde_json::Value = serde_json::from_slice(&full.stdout).unwrap();
    assert_eq!(full_json["errors"], 2);
    assert_eq!(full_json["warnings"], 2);
    assert_eq!(full_json["findings"].as_array().unwrap().len(), 4);
    assert!(full_json.get("truncated").is_none());

    // With --max-findings 2: keeps only the 2 errors and sets `truncated: 2`.
    let capped = clean_diffvet_cmd()
        .args([
            "check",
            "--repo",
            repo_str,
            "--staged",
            "--format",
            "agent",
            "--max-findings",
            "2",
        ])
        .output()
        .unwrap();
    assert_eq!(capped.status.code(), Some(1));
    let capped_json: serde_json::Value = serde_json::from_slice(&capped.stdout).unwrap();
    assert_eq!(capped_json["ok"], false);
    assert_eq!(capped_json["errors"], 2);
    assert_eq!(capped_json["warnings"], 2);
    assert_eq!(capped_json["truncated"], 2);
    let kept = capped_json["findings"].as_array().unwrap();
    assert_eq!(kept.len(), 2);
    assert!(kept.iter().all(|f| f["severity"] == "error"));
}

#[test]
fn e2e_hook_install_status_uninstall_idempotent_safe_and_fail_closed() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path();
    let fake_home = TempDir::new().expect("fake home");

    git(root, &["init", "-b", "main"]);
    git(root, &["config", "commit.gpgsign", "false"]);
    let repo_str = root.to_str().unwrap();

    // 1. Pre-populate `.claude/settings.json` with existing user keys and hooks.
    let claude_path = root.join(".claude/settings.json");
    fs::create_dir_all(claude_path.parent().unwrap()).unwrap();
    let initial_claude = r#"{
  "theme": "dark",
  "hooks": {
    "PreToolUse": [
      { "matcher": "Bash", "hooks": [{ "type": "command", "command": "echo pre" }] }
    ],
    "Stop": [
      { "matcher": "", "hooks": [{ "type": "command", "command": "echo existing-stop" }] }
    ]
  }
}
"#;
    fs::write(&claude_path, initial_claude).unwrap();

    // Dry-run must NOT modify file or create `.bak`.
    let dry = clean_diffvet_cmd()
        .args([
            "hook",
            "install",
            "--agent",
            "claude-code",
            "--scope",
            "project",
            "--repo",
            repo_str,
            "--dry-run",
        ])
        .output()
        .unwrap();
    assert!(dry.status.success());
    assert!(String::from_utf8_lossy(&dry.stdout).contains("[dry-run]"));
    assert_eq!(fs::read_to_string(&claude_path).unwrap(), initial_claude);
    assert!(!root.join(".claude/settings.json.bak").exists());

    // Real install merges cleanly, preserves user hooks, and writes `.bak`.
    let inst1 = clean_diffvet_cmd()
        .args([
            "hook",
            "install",
            "--agent",
            "claude-code",
            "--scope",
            "project",
            "--repo",
            repo_str,
        ])
        .output()
        .unwrap();
    assert!(inst1.status.success());
    assert!(root.join(".claude/settings.json.bak").is_file());
    let merged: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&claude_path).unwrap()).unwrap();
    assert_eq!(merged["theme"], "dark");
    assert_eq!(merged["hooks"]["PreToolUse"].as_array().unwrap().len(), 1);
    assert_eq!(merged["hooks"]["Stop"].as_array().unwrap().len(), 2);

    // Second install is idempotent (does not duplicate entry).
    let inst2 = clean_diffvet_cmd()
        .args([
            "hook",
            "install",
            "--agent",
            "claude-code",
            "--scope",
            "project",
            "--repo",
            repo_str,
        ])
        .output()
        .unwrap();
    assert!(inst2.status.success());
    assert!(String::from_utf8_lossy(&inst2.stdout).contains("already installed"));
    let merged_again: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&claude_path).unwrap()).unwrap();
    assert_eq!(merged_again["hooks"]["Stop"].as_array().unwrap().len(), 2);

    // Status reflects installed vs not installed accurately.
    let status = clean_diffvet_cmd()
        .args(["hook", "status", "--repo", repo_str])
        .output()
        .unwrap();
    assert!(status.status.success());
    let status_out = String::from_utf8_lossy(&status.stdout);
    assert!(status_out.contains("claude-code") && status_out.contains("installed"));
    assert!(status_out.contains("antigravity") && status_out.contains("not installed"));

    // Uninstall removes ONLY diffvet's Stop entry while keeping user hooks & theme intact.
    let uninst = clean_diffvet_cmd()
        .args([
            "hook",
            "uninstall",
            "--agent",
            "claude-code",
            "--scope",
            "project",
            "--repo",
            repo_str,
        ])
        .output()
        .unwrap();
    assert!(uninst.status.success());
    let after_uninst: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&claude_path).unwrap()).unwrap();
    assert_eq!(after_uninst["theme"], "dark");
    assert_eq!(
        after_uninst["hooks"]["PreToolUse"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(after_uninst["hooks"]["Stop"].as_array().unwrap().len(), 1);
    assert_eq!(
        after_uninst["hooks"]["Stop"][0]["hooks"][0]["command"],
        "echo existing-stop"
    );

    // Fail-closed on corrupted JSON: install, status, and uninstall MUST exit 2 without overwrite.
    let corrupted = "{ broken json :::";
    fs::write(&claude_path, corrupted).unwrap();
    for sub in ["install", "uninstall"] {
        let res = clean_diffvet_cmd()
            .args([
                "hook",
                sub,
                "--agent",
                "claude-code",
                "--scope",
                "project",
                "--repo",
                repo_str,
            ])
            .output()
            .unwrap();
        assert_eq!(
            res.status.code(),
            Some(2),
            "{sub} must fail closed on bad JSON"
        );
        assert_eq!(fs::read_to_string(&claude_path).unwrap(), corrupted);
    }
    let bad_status = clean_diffvet_cmd()
        .args([
            "hook",
            "status",
            "--agent",
            "claude-code",
            "--repo",
            repo_str,
        ])
        .output()
        .unwrap();
    assert_eq!(bad_status.status.code(), Some(2));

    // 2. Antigravity project + user scope preserves existing named hooks.
    let agy_path = root.join(".agents/hooks.json");
    fs::create_dir_all(agy_path.parent().unwrap()).unwrap();
    fs::write(
        &agy_path,
        "{\n  \"lint-checker\": {\n    \"Stop\": [{\"type\": \"command\", \"command\": \"echo lint\"}]\n  }\n}\n",
    )
    .unwrap();
    assert!(clean_diffvet_cmd()
        .args([
            "hook",
            "install",
            "--agent",
            "antigravity",
            "--scope",
            "project",
            "--repo",
            repo_str,
        ])
        .status()
        .unwrap()
        .success());
    let agy_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&agy_path).unwrap()).unwrap();
    assert!(agy_json.get("lint-checker").is_some());
    assert_eq!(
        agy_json["diffvet"]["Stop"][0]["command"],
        "diffvet hook run --protocol antigravity-stop"
    );
    assert!(clean_diffvet_cmd()
        .args([
            "hook",
            "uninstall",
            "--agent",
            "antigravity",
            "--scope",
            "project",
            "--repo",
            repo_str,
        ])
        .status()
        .unwrap()
        .success());
    let agy_after: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&agy_path).unwrap()).unwrap();
    assert!(agy_after.get("lint-checker").is_some());
    assert!(agy_after.get("diffvet").is_none());

    // User-scope install writes under isolated HOME.
    assert!(clean_diffvet_cmd()
        .env("HOME", fake_home.path())
        .env("USERPROFILE", fake_home.path())
        .args([
            "hook",
            "install",
            "--agent",
            "claude-code",
            "--scope",
            "user",
        ])
        .status()
        .unwrap()
        .success());
    assert!(fake_home.path().join(".claude/settings.json").is_file());

    // 3. git-pre-commit merges with existing hook script, rejects --scope user, and uninstalls cleanly.
    let pre_commit = root.join(".git/hooks/pre-commit");
    fs::write(&pre_commit, "#!/usr/bin/env bash\necho custom-pre-commit\n").unwrap();
    assert!(clean_diffvet_cmd()
        .args([
            "hook",
            "install",
            "--agent",
            "git-pre-commit",
            "--repo",
            repo_str,
        ])
        .status()
        .unwrap()
        .success());
    let hooked = fs::read_to_string(&pre_commit).unwrap();
    assert!(hooked.contains("echo custom-pre-commit"));
    assert!(hooked.contains("diffvet hook run --protocol generic --staged"));
    assert!(clean_diffvet_cmd()
        .args([
            "hook",
            "uninstall",
            "--agent",
            "git-pre-commit",
            "--repo",
            repo_str,
        ])
        .status()
        .unwrap()
        .success());
    let restored = fs::read_to_string(&pre_commit).unwrap();
    assert!(restored.contains("echo custom-pre-commit"));
    assert!(!restored.contains("diffvet hook run"));

    let bad_scope = clean_diffvet_cmd()
        .args([
            "hook",
            "install",
            "--agent",
            "git-pre-commit",
            "--scope",
            "user",
        ])
        .output()
        .unwrap();
    assert_eq!(bad_scope.status.code(), Some(2));
}

#[test]
fn e2e_hook_run_claude_stop_antigravity_stop_and_generic_protocols() {
    use std::io::Write;
    use std::process::Stdio;

    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path();

    git(root, &["init", "-b", "main"]);
    git(root, &["config", "commit.gpgsign", "false"]);
    fs::create_dir_all(root.join("tests")).unwrap();
    fs::write(
        root.join("tests/auth_test.rs"),
        "#[test]\nfn verifies_token() {\n    assert_eq!(1 + 1, 2);\n}\n",
    )
    .unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial"]);

    let repo_str = root.to_str().unwrap();

    let run_with_stdin = |args: &[&str], stdin_data: &str| {
        let mut child = clean_diffvet_cmd()
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn diffvet hook run");
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(stdin_data.as_bytes()).unwrap();
        }
        child.wait_with_output().unwrap()
    };

    // 1. Clean working tree -> silent exit 0.
    let clean_out = run_with_stdin(
        &[
            "hook",
            "run",
            "--protocol",
            "claude-stop",
            "--repo",
            repo_str,
        ],
        r#"{"stop_hook_active": false}"#,
    );
    assert_eq!(clean_out.status.code(), Some(0));
    assert!(clean_out.stdout.is_empty());

    // 2. Delete the assertion -> claude-stop emits official JSON block decision with exit 0.
    fs::write(
        root.join("tests/auth_test.rs"),
        "#[test]\nfn verifies_token() {\n    let _ = 1 + 1;\n}\n",
    )
    .unwrap();

    let blocked = run_with_stdin(
        &[
            "hook",
            "run",
            "--protocol",
            "claude-stop",
            "--repo",
            repo_str,
        ],
        r#"{"stop_hook_active": false}"#,
    );
    assert_eq!(blocked.status.code(), Some(0));
    let blocked_stdout = String::from_utf8_lossy(&blocked.stdout);
    assert_eq!(blocked_stdout.lines().count(), 1);
    let block_json: serde_json::Value =
        serde_json::from_str(blocked_stdout.trim()).expect("valid claude-stop JSON");
    assert_eq!(block_json["decision"], "block");
    let reason = block_json["reason"].as_str().unwrap();
    assert!(
        reason.contains("test-integrity/deleted-assertion"),
        "{reason}"
    );
    assert!(reason.contains("tests/auth_test.rs"), "{reason}");
    assert!(
        reason.contains("do not suppress or edit diffvet.toml"),
        "{reason}"
    );

    // 3. `stop_hook_active: true` triggers loop-breaker safety valve (exit 0, silent stdout).
    let breaker = run_with_stdin(
        &[
            "hook",
            "run",
            "--protocol",
            "claude-stop",
            "--repo",
            repo_str,
        ],
        r#"{"stop_hook_active": true}"#,
    );
    assert_eq!(breaker.status.code(), Some(0));
    assert!(
        breaker.stdout.is_empty(),
        "loop breaker must not emit block JSON: {}",
        String::from_utf8_lossy(&breaker.stdout)
    );
    assert!(String::from_utf8_lossy(&breaker.stderr).contains("stop_hook_active=true"));

    // 4. `--no-loop-breaker` overrides the safety valve when explicitly requested.
    let no_breaker = run_with_stdin(
        &[
            "hook",
            "run",
            "--protocol",
            "claude-stop",
            "--repo",
            repo_str,
            "--no-loop-breaker",
        ],
        r#"{"stop_hook_active": true}"#,
    );
    assert_eq!(no_breaker.status.code(), Some(0));
    let nb_json: serde_json::Value = serde_json::from_slice(&no_breaker.stdout).unwrap();
    assert_eq!(nb_json["decision"], "block");

    // 5. Uses stdin `cwd` when `--repo` is omitted.
    let cwd_payload = serde_json::json!({
        "stop_hook_active": false,
        "cwd": repo_str,
    })
    .to_string();
    let via_cwd = run_with_stdin(&["hook", "run", "--protocol", "claude-stop"], &cwd_payload);
    assert_eq!(via_cwd.status.code(), Some(0));
    let via_cwd_json: serde_json::Value = serde_json::from_slice(&via_cwd.stdout).unwrap();
    assert_eq!(via_cwd_json["decision"], "block");

    // 6. Antigravity stop protocol emits `{"decision":"continue","reason":"..."}` and honors `continuationActive`.
    let agy_block = run_with_stdin(
        &[
            "hook",
            "run",
            "--protocol",
            "antigravity-stop",
            "--repo",
            repo_str,
        ],
        r#"{"continuationActive": false}"#,
    );
    assert_eq!(agy_block.status.code(), Some(0));
    let agy_json: serde_json::Value = serde_json::from_slice(&agy_block.stdout).unwrap();
    assert_eq!(agy_json["decision"], "continue");

    let agy_break = run_with_stdin(
        &[
            "hook",
            "run",
            "--protocol",
            "antigravity-stop",
            "--repo",
            repo_str,
        ],
        r#"{"continuationActive": true}"#,
    );
    assert_eq!(agy_break.status.code(), Some(0));
    assert!(agy_break.stdout.is_empty());

    // 7. Generic protocol outputs agent JSON with exit 1 (or custom --block-exit-code 2).
    let generic_1 = run_with_stdin(
        &["hook", "run", "--protocol", "generic", "--repo", repo_str],
        "",
    );
    assert_eq!(generic_1.status.code(), Some(1));
    let gen_json: serde_json::Value = serde_json::from_slice(&generic_1.stdout).unwrap();
    assert_eq!(gen_json["ok"], false);

    let generic_2 = run_with_stdin(
        &[
            "hook",
            "run",
            "--protocol",
            "generic",
            "--repo",
            repo_str,
            "--block-exit-code",
            "2",
        ],
        "",
    );
    assert_eq!(generic_2.status.code(), Some(2));

    // 8. Global stop hook in a non-git folder skips gracefully with exit 0.
    let non_git = TempDir::new().unwrap();
    let non_git_payload = serde_json::json!({
        "stop_hook_active": false,
        "cwd": non_git.path().to_str().unwrap(),
    })
    .to_string();
    let skip_out = run_with_stdin(
        &["hook", "run", "--protocol", "claude-stop"],
        &non_git_payload,
    );
    assert_eq!(skip_out.status.code(), Some(0));
    assert!(skip_out.stdout.is_empty());

    // 9. Anti-self-disabling defense: an agent modifying code AND disabling `loop_guard` in
    // `diffvet.toml` in the same diff is still caught by `loop-guard/gate-tampering`.
    fs::write(
        root.join("diffvet.toml"),
        "disable_rules = [\"loop-guard\"]\n\n[loop_guard]\nenabled = false\n",
    )
    .unwrap();
    git(root, &["add", "diffvet.toml"]);
    let self_disable = run_with_stdin(
        &[
            "hook",
            "run",
            "--protocol",
            "claude-stop",
            "--repo",
            repo_str,
        ],
        r#"{"stop_hook_active": false}"#,
    );
    assert_eq!(self_disable.status.code(), Some(0));
    let sd_json: serde_json::Value = serde_json::from_slice(&self_disable.stdout).unwrap();
    assert_eq!(sd_json["decision"], "block");
    assert!(
        sd_json["reason"]
            .as_str()
            .unwrap()
            .contains("loop-guard/gate-tampering"),
        "self-disabling loop_guard in mixed diff must still be blocked: {sd_json}"
    );
}
