use clap::{Parser, Subcommand, ValueEnum};
use diffvet::config::STARTER_CONFIG;
use diffvet::hook::{
    check_status, execute_check, install_hook, run_hook, uninstall_hook, CheckRequest, HookAgent,
    HookProtocol, HookRunRequest, HookScope, DEFAULT_HOOK_MAX_FINDINGS,
};
use diffvet::rules::RULE_CATALOG;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Debug, Parser)]
#[command(
    name = "diffvet",
    version,
    about = "50ms deterministic diff & PR gate for AI-generated code"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum OutputFormat {
    /// Auto-detect: compact agent JSON inside an AI coding agent, human output otherwise
    Auto,
    Human,
    Agent,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResolvedFormat {
    Human,
    Agent,
    Json,
}

fn resolve_output_format(requested: OutputFormat, detected_agent: Option<&str>) -> ResolvedFormat {
    match requested {
        OutputFormat::Auto => {
            if detected_agent.is_some() {
                ResolvedFormat::Agent
            } else {
                ResolvedFormat::Human
            }
        }
        OutputFormat::Human => ResolvedFormat::Human,
        OutputFormat::Agent => ResolvedFormat::Agent,
        OutputFormat::Json => ResolvedFormat::Json,
    }
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Vet git diff changes (working tree, staged, or branch range)
    Check {
        /// Repository path (defaults to current directory)
        #[arg(long, default_value = ".")]
        repo: PathBuf,

        /// Explicit path to diffvet.toml
        #[arg(long)]
        config: Option<PathBuf>,

        /// Vet only staged changes (`git diff --cached`)
        #[arg(long, conflicts_with_all = ["base", "range", "diff_file"])]
        staged: bool,

        /// Compare against a base ref (`<base>...HEAD`)
        #[arg(long, conflicts_with_all = ["staged", "range", "diff_file"])]
        base: Option<String>,

        /// Compare an explicit git range (`<a..b>` or `<a...b>`)
        #[arg(long, conflicts_with_all = ["staged", "base", "diff_file"])]
        range: Option<String>,

        /// Vet a raw unified diff file instead of invoking `git diff`
        #[arg(long, conflicts_with_all = ["staged", "base", "range"])]
        diff_file: Option<PathBuf>,

        /// Output format: auto (default: agent JSON inside an AI coding agent, human otherwise), human, agent, or json
        #[arg(long, value_enum, default_value_t = OutputFormat::Auto)]
        format: OutputFormat,

        /// Treat warnings as errors (exit code 1)
        #[arg(long)]
        fail_on_warn: bool,

        /// Fail if diff touches more than N files
        #[arg(long)]
        max_files: Option<usize>,

        /// Restrict allowed changed files to matching glob(s); repeatable
        #[arg(long = "allow")]
        allow: Vec<String>,

        /// Require cryptographically signed commits (`git commit -S`)
        #[arg(long)]
        require_signed: bool,

        /// Promote production `.unwrap()` warnings to errors
        #[arg(long)]
        strict_unwrap: bool,

        /// Cap findings emitted in output (keeps errors before warnings; sets `truncated` when exceeded)
        #[arg(long)]
        max_findings: Option<usize>,
    },

    /// Manage and run coding agent / git verification hooks
    Hook {
        #[command(subcommand)]
        action: HookCommands,
    },

    /// Write a starter diffvet.toml in the current repository
    Init {
        /// Destination path (defaults to ./diffvet.toml)
        #[arg(long, default_value = "diffvet.toml")]
        path: PathBuf,

        /// Overwrite existing config file
        #[arg(long)]
        force: bool,
    },

    /// List all built-in rules and default severities
    Rules,
}

#[derive(Debug, Subcommand)]
enum HookCommands {
    /// Idempotently install a diffvet verification hook without clobbering existing hooks
    Install {
        /// Target agent or git hook
        #[arg(long, value_enum)]
        agent: HookAgent,

        /// Target scope: project (default) or user
        #[arg(long, value_enum, default_value_t = HookScope::Project)]
        scope: HookScope,

        /// Repository path for project-scoped installation (defaults to current directory)
        #[arg(long, default_value = ".")]
        repo: PathBuf,

        /// Preview changes without writing to disk
        #[arg(long)]
        dry_run: bool,
    },

    /// Show installation status for diffvet hooks
    Status {
        /// Filter by a specific agent/hook (omit to inspect all hooks for the scope)
        #[arg(long, value_enum)]
        agent: Option<HookAgent>,

        /// Scope to inspect: project (default) or user
        #[arg(long, value_enum, default_value_t = HookScope::Project)]
        scope: HookScope,

        /// Repository path for project-scoped checks (defaults to current directory)
        #[arg(long, default_value = ".")]
        repo: PathBuf,
    },

    /// Remove only diffvet-managed hooks, preserving all other user hooks
    Uninstall {
        /// Target agent or git hook
        #[arg(long, value_enum)]
        agent: HookAgent,

        /// Target scope: project (default) or user
        #[arg(long, value_enum, default_value_t = HookScope::Project)]
        scope: HookScope,

        /// Repository path for project-scoped removal (defaults to current directory)
        #[arg(long, default_value = ".")]
        repo: PathBuf,

        /// Preview changes without writing to disk
        #[arg(long)]
        dry_run: bool,
    },

    /// Execute diffvet using an agent Stop Hook or generic blocking protocol
    Run {
        /// Hook protocol adapter
        #[arg(long, value_enum)]
        protocol: HookProtocol,

        /// Repository path (defaults to stdin payload `cwd` if present, else current directory)
        #[arg(long)]
        repo: Option<PathBuf>,

        /// Explicit path to diffvet.toml
        #[arg(long)]
        config: Option<PathBuf>,

        /// Vet only staged changes (`git diff --cached`)
        #[arg(long, conflicts_with_all = ["base", "range", "diff_file"])]
        staged: bool,

        /// Compare against a base ref (`<base>...HEAD`)
        #[arg(long, conflicts_with_all = ["staged", "range", "diff_file"])]
        base: Option<String>,

        /// Compare an explicit git range (`<a..b>` or `<a...b>`)
        #[arg(long, conflicts_with_all = ["staged", "base", "diff_file"])]
        range: Option<String>,

        /// Vet a raw unified diff file instead of invoking `git diff`
        #[arg(long, conflicts_with_all = ["staged", "base", "range"])]
        diff_file: Option<PathBuf>,

        /// Treat warnings as errors
        #[arg(long)]
        fail_on_warn: bool,

        /// Fail if diff touches more than N files
        #[arg(long)]
        max_files: Option<usize>,

        /// Restrict allowed changed files to matching glob(s); repeatable
        #[arg(long = "allow")]
        allow: Vec<String>,

        /// Require cryptographically signed commits (`git commit -S`)
        #[arg(long)]
        require_signed: bool,

        /// Promote production `.unwrap()` warnings to errors
        #[arg(long)]
        strict_unwrap: bool,

        /// Cap findings emitted in hook feedback (default: 20)
        #[arg(long, default_value_t = DEFAULT_HOOK_MAX_FINDINGS)]
        max_findings: usize,

        /// Exit code used on failure in `--protocol generic` mode (default: 1)
        #[arg(long)]
        block_exit_code: Option<u8>,

        /// Disable automatic loop-breaker bypass when `stop_hook_active` / `continuationActive` is true
        #[arg(long)]
        no_loop_breaker: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Commands::Rules => {
            for (id, sev, desc) in RULE_CATALOG {
                println!("{sev:<5}  {id:<34}  {desc}");
            }
            ExitCode::SUCCESS
        }
        Commands::Init { path, force } => {
            if path.exists() && !force {
                eprintln!(
                    "diffvet: {} already exists (use --force to overwrite)",
                    path.display()
                );
                return ExitCode::from(2);
            }
            if let Err(e) = fs::write(&path, STARTER_CONFIG) {
                eprintln!("diffvet: failed to write {}: {e}", path.display());
                return ExitCode::from(2);
            }
            println!("diffvet: wrote {}", path.display());
            ExitCode::SUCCESS
        }
        Commands::Check {
            repo,
            config,
            staged,
            base,
            range,
            diff_file,
            format,
            fail_on_warn,
            max_files,
            allow,
            require_signed,
            strict_unwrap,
            max_findings,
        } => {
            let req = CheckRequest {
                repo,
                config,
                staged,
                base,
                range,
                diff_file,
                fail_on_warn,
                max_files,
                allow,
                require_signed,
                strict_unwrap,
                max_findings,
            };
            match execute_check(&req) {
                Ok(report) => {
                    let effective =
                        resolve_output_format(format, diffvet::agent::detect_agent().as_deref());
                    match effective {
                        ResolvedFormat::Human => print!("{}", report.render_human()),
                        ResolvedFormat::Agent => print!("{}", report.render_agent_json()),
                        ResolvedFormat::Json => {
                            let pretty = serde_json::to_string_pretty(&report)
                                .unwrap_or_else(|_| report.render_agent_json());
                            println!("{pretty}");
                        }
                    }
                    if report.ok {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::from(1)
                    }
                }
                Err(e) => {
                    eprintln!("diffvet: {e}");
                    ExitCode::from(2)
                }
            }
        }
        Commands::Hook { action } => match action {
            HookCommands::Install {
                agent,
                scope,
                repo,
                dry_run,
            } => match install_hook(agent, scope, &repo, dry_run) {
                Ok(msg) => {
                    println!("{msg}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("diffvet: {e}");
                    ExitCode::from(2)
                }
            },
            HookCommands::Status { agent, scope, repo } => {
                let entries = check_status(agent, scope, &repo);
                let mut had_error = false;
                for entry in entries {
                    let path_str = entry
                        .path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "-".to_string());
                    match entry.state {
                        Ok(true) => println!(
                            "{:<14} ({:<7})  installed      {}",
                            entry.agent.as_str(),
                            entry.scope.as_str(),
                            path_str
                        ),
                        Ok(false) => println!(
                            "{:<14} ({:<7})  not installed  {}",
                            entry.agent.as_str(),
                            entry.scope.as_str(),
                            path_str
                        ),
                        Err(e) => {
                            had_error = true;
                            eprintln!(
                                "{:<14} ({:<7})  ERROR          {} ({e})",
                                entry.agent.as_str(),
                                entry.scope.as_str(),
                                path_str
                            );
                        }
                    }
                }
                if had_error {
                    ExitCode::from(2)
                } else {
                    ExitCode::SUCCESS
                }
            }
            HookCommands::Uninstall {
                agent,
                scope,
                repo,
                dry_run,
            } => match uninstall_hook(agent, scope, &repo, dry_run) {
                Ok(msg) => {
                    println!("{msg}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("diffvet: {e}");
                    ExitCode::from(2)
                }
            },
            HookCommands::Run {
                protocol,
                repo,
                config,
                staged,
                base,
                range,
                diff_file,
                fail_on_warn,
                max_files,
                allow,
                require_signed,
                strict_unwrap,
                max_findings,
                block_exit_code,
                no_loop_breaker,
            } => {
                let req = HookRunRequest {
                    protocol,
                    repo,
                    config,
                    staged,
                    base,
                    range,
                    diff_file,
                    fail_on_warn,
                    max_files,
                    allow,
                    require_signed,
                    strict_unwrap,
                    max_findings,
                    block_exit_code,
                    no_loop_breaker,
                };
                run_hook(&req)
            }
        },
    }
}
