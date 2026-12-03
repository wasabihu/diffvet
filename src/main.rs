use clap::{Parser, Subcommand, ValueEnum};
use diffvet::config::{Config, STARTER_CONFIG};
use diffvet::diff::{git_repo_root, parse_unified_diff, DiffTarget};
use diffvet::rules::{vet_diffs, vet_repo, RULE_CATALOG};
use std::collections::HashMap;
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
        } => {
            let report_res = if let Some(df) = diff_file {
                let raw = match fs::read_to_string(&df) {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("diffvet: failed to read {}: {e}", df.display());
                        return ExitCode::from(2);
                    }
                };
                let mut cfg = match Config::load_from_repo(&repo, config.as_deref()) {
                    Ok(c) => c,
                    Err(e) => {
                        eprintln!("diffvet: {e}");
                        return ExitCode::from(2);
                    }
                };
                apply_cli_overrides(&mut cfg, max_files, allow, require_signed, strict_unwrap);
                let parsed = parse_unified_diff(&raw);
                let mut sources = HashMap::new();
                for f in &parsed {
                    if !f.is_deleted && !f.is_binary {
                        if let Ok(s) = fs::read_to_string(repo.join(&f.new_path)) {
                            sources.insert(f.new_path.clone(), s);
                        }
                    }
                }
                Ok(vet_diffs(&parsed, &sources, &cfg, fail_on_warn))
            } else {
                let root = match git_repo_root(&repo) {
                    Ok(r) => r,
                    Err(e) => {
                        eprintln!("diffvet: {e}");
                        return ExitCode::from(2);
                    }
                };
                let mut cfg = match Config::load_from_repo(&root, config.as_deref()) {
                    Ok(c) => c,
                    Err(e) => {
                        eprintln!("diffvet: {e}");
                        return ExitCode::from(2);
                    }
                };
                apply_cli_overrides(&mut cfg, max_files, allow, require_signed, strict_unwrap);
                let target = if staged {
                    DiffTarget::Staged
                } else if let Some(b) = base {
                    if b.trim().is_empty() {
                        eprintln!("diffvet: --base must not be empty");
                        return ExitCode::from(2);
                    }
                    DiffTarget::Base(b)
                } else if let Some(r) = range {
                    if r.trim().is_empty() {
                        eprintln!("diffvet: --range must not be empty");
                        return ExitCode::from(2);
                    }
                    DiffTarget::Range(r)
                } else {
                    DiffTarget::WorkingTree
                };
                vet_repo(&root, &target, &cfg, fail_on_warn)
            };

            match report_res {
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
    }
}

fn apply_cli_overrides(
    cfg: &mut Config,
    max_files: Option<usize>,
    allow: Vec<String>,
    require_signed: bool,
    strict_unwrap: bool,
) {
    if let Some(m) = max_files {
        cfg.scope.max_files = Some(m);
    }
    if !allow.is_empty() {
        cfg.scope.allow = allow;
    }
    if require_signed {
        cfg.pr_hygiene.require_signed = true;
    }
    if strict_unwrap {
        cfg.slop_guard.strict_unwrap = true;
    }
}
