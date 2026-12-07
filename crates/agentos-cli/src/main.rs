mod cli;
mod commands;

use agentos_core::error::AgentOsError;
use agentos_core::paths::AgentOsPaths;
use clap::Parser;
use cli::{Cli, Commands};
use std::process::ExitCode;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();

    let filter = if cli.verbose {
        EnvFilter::new("debug")
    } else {
        EnvFilter::new("warn")
    };
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .try_init();

    match run_cli(&cli).await {
        Ok(code) => ExitCode::from(code),
        Err(err) => {
            if let Some(aos_err) = err.downcast_ref::<AgentOsError>() {
                if cli.json {
                    println!(
                        "{}",
                        serde_json::json!({ "status": "error", "error": aos_err.to_string(), "code": aos_err.exit_code() })
                    );
                } else {
                    eprintln!("error: {aos_err}");
                }
                ExitCode::from(aos_err.exit_code() as u8)
            } else {
                if cli.json {
                    println!(
                        "{}",
                        serde_json::json!({ "status": "error", "error": err.to_string(), "code": 1 })
                    );
                } else {
                    eprintln!("error: {err}");
                }
                ExitCode::from(1)
            }
        }
    }
}

async fn run_cli(cli: &Cli) -> anyhow::Result<u8> {
    let paths = AgentOsPaths::resolve(
        cli.repo.as_deref(),
        cli.home.as_deref(),
        cli.target_home.as_deref(),
    )?;

    match &cli.command {
        Commands::Install => commands::diagnostics::cmd_install(&paths, cli.json),
        Commands::Doctor => commands::diagnostics::cmd_doctor(&paths, cli.json).await,
        Commands::Status => commands::diagnostics::cmd_status(&paths, cli.json),
        Commands::Sync(args) => commands::diagnostics::cmd_sync(&paths, args, false, cli.json),
        Commands::Rollback(args) => commands::diagnostics::cmd_rollback(&paths, args, cli.json),
        Commands::Update(args) => commands::diagnostics::cmd_update(&paths, args, cli.json).await,
        Commands::Tools { action } => commands::diagnostics::cmd_tools(&paths, action, cli.json),
        Commands::Skills { action } => commands::diagnostics::cmd_skills(&paths, action, cli.json),
        Commands::Agents { action } => commands::diagnostics::cmd_agents(&paths, action, cli.json),
        Commands::Profiles { action } => {
            commands::diagnostics::cmd_profiles(&paths, action, cli.json)
        }
        Commands::Use(args) => commands::diagnostics::cmd_use(&paths, args, cli.json),
        Commands::Providers { action } => {
            commands::diagnostics::cmd_providers(&paths, action, cli.json).await
        }
        Commands::Route(args) => commands::diagnostics::cmd_route(&paths, args, cli.json).await,
        Commands::Models { action } => commands::diagnostics::cmd_models(action, cli.json).await,
        Commands::Init(args) => commands::diagnostics::cmd_init(args, cli.json),
        Commands::Context(args) => commands::diagnostics::cmd_context(&paths, args, cli.json),
        Commands::Run(args) => commands::run::cmd_run(&paths, args, cli.json).await,
        Commands::Sessions { action } => commands::run::cmd_sessions(&paths, action, cli.json),
        Commands::Resume(args) => commands::run::cmd_resume(&paths, args, cli.json).await,
    }
}
