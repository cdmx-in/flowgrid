#![forbid(unsafe_code)]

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
    /// Run the server (not implemented yet)
    Server,
    /// Manage a runner on this host (not implemented yet)
    #[command(subcommand)]
    Runner(Runner),
    /// Check a pipeline file (not implemented yet)
    Lint,
    /// Back up the data directory (not implemented yet)
    Backup,
}

#[derive(Subcommand)]
enum Runner {
    /// Register this host with a server (not implemented yet)
    Register,
    /// Take and run jobs (not implemented yet)
    Run,
}

fn main() -> ExitCode {
    Cli::parse();
    // No subcommand does anything yet, and none may look as if it succeeded.
    eprintln!("millgate: not implemented yet");
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    #[test]
    fn cli_definition_is_valid() {
        <super::Cli as clap::CommandFactory>::command().debug_assert();
    }
}
