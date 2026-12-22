#![forbid(unsafe_code)]

mod protocol;
mod runner;
mod server;

use clap::{Parser, Subcommand};
use std::process::ExitCode;

/// Self-hosted CI/CD server and job runner.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the server
    Server(server::Options),
    /// Manage a runner on this host
    #[command(subcommand)]
    Runner(runner::Command),
    /// Check a pipeline file (not implemented yet)
    Lint,
    /// Back up the data directory (not implemented yet)
    Backup,
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    tracing_subscriber::fmt().json().with_target(false).init();
    let result = match cli.command {
        Command::Server(options) => server::run(options).await,
        Command::Runner(command) => runner::run(command).await,
        // None of these may look as if it succeeded.
        Command::Lint | Command::Backup => Err(anyhow::anyhow!("not implemented yet")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("millgate: {error:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn cli_definition_is_valid() {
        <super::Cli as clap::CommandFactory>::command().debug_assert();
    }
}
