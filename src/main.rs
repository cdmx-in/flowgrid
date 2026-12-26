#![forbid(unsafe_code)]

mod checks;
mod forge;
mod hash;
mod healthcheck;
mod jenkins;
mod mask;
mod net;
mod oidc;
mod pipeline;
mod protocol;
mod runner;
mod secrets;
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
    Server(Box<server::Options>),
    /// Manage a runner on this host
    #[command(subcommand)]
    Runner(runner::Command),
    /// Ask this host's server whether it is ready: for a container's HEALTHCHECK. Exits 0 or 1
    Healthcheck(healthcheck::Options),
    /// Check a pipeline file
    Lint {
        #[arg(default_value = pipeline::FILE)]
        file: std::path::PathBuf,
        /// The server's --max-step-timeout
        #[arg(long, default_value_t = pipeline::DEFAULT_MAX_TIMEOUT)]
        max_step_timeout: u64,
    },
    /// Move from another CI server
    #[command(subcommand)]
    Migrate(jenkins::cli::Command),
    /// Back up the data directory (not implemented yet)
    Backup,
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    tracing_subscriber::fmt().json().with_target(false).init();
    let result = match cli.command {
        Command::Migrate(jenkins::cli::Command::Jenkins(options)) => {
            return match jenkins::cli::run(options).await {
                Ok(code) => ExitCode::from(code),
                Err(error) => {
                    eprintln!("flowgrid: {error:#}");
                    ExitCode::FAILURE
                }
            };
        }
        Command::Server(options) => server::run(*options).await,
        Command::Runner(command) => runner::run(command).await,
        Command::Healthcheck(options) => healthcheck::run(options).await,
        Command::Lint {
            file,
            max_step_timeout,
        } => lint(&file, max_step_timeout),
        // It must not look as if it succeeded.
        Command::Backup => Err(anyhow::anyhow!("not implemented yet")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("flowgrid: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn lint(file: &std::path::Path, max_timeout: u64) -> anyhow::Result<()> {
    use anyhow::Context;
    use std::io::Read;
    let mut source = Vec::new();
    std::fs::File::open(file)
        .with_context(|| format!("cannot read {}", file.display()))?
        .take(pipeline::MAX_BYTES as u64 + 1)
        .read_to_end(&mut source)?;
    // The same message the run would show.
    pipeline::parse(&source, max_timeout).map_err(|e| anyhow::anyhow!("{e}"))?;
    // What parsed is UTF-8. Warnings do not fail the check.
    for warning in checks::check(&String::from_utf8_lossy(&source), max_timeout).warnings {
        let line = warning.line.unwrap_or(1);
        eprintln!("{}:{line}: warning: {}", file.display(), warning.message);
    }
    println!("{}: ok", file.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn cli_definition_is_valid() {
        <super::Cli as clap::CommandFactory>::command().debug_assert();
    }
}
