mod auth;
mod cli;
mod config;
mod error;
mod lock;
mod retry;
mod schedule;
mod spotify;
mod systemd;
mod token;

use std::process;

use clap::Parser;
use cli::{AuthCommands, Commands, SystemdCommands};

use error::BgmError;

#[tokio::main]
async fn main() {
    init_logging();

    let cli = cli::Cli::parse();

    let result = run(cli).await;

    match result {
        Ok(()) => {}
        Err(e) => {
            tracing::error!("{e}");
            process::exit(e.exit_code());
        }
    }
}

async fn run(cli: cli::Cli) -> Result<(), BgmError> {
    match cli.command {
        Commands::Auth { command } => match command {
            AuthCommands::Login => auth::cmd_login(&cli.config, &cli.token).await,
        },

        Commands::Playlists => spotify::cmd_playlists(&cli.config, &cli.token).await,

        Commands::Devices => spotify::cmd_devices(&cli.config, &cli.token).await,

        Commands::Start { scheduled } => {
            let _lock = lock::acquire()?;
            spotify::cmd_start(&cli.config, &cli.token, scheduled).await
        }

        Commands::Stop { scheduled } => {
            let _lock = lock::acquire()?;
            spotify::cmd_stop(&cli.config, &cli.token, scheduled).await
        }

        Commands::Status => spotify::cmd_status(&cli.config, &cli.token).await,

        Commands::Systemd { command } => match command {
            SystemdCommands::Install => systemd::cmd_install(&cli.config).await,
        },
    }
}

fn init_logging() {
    use tracing_subscriber::{fmt, EnvFilter};

    let filter = EnvFilter::try_from_env("BGMCTL_LOG")
        .unwrap_or_else(|_| EnvFilter::new("info"));

    fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(false)
        .compact()
        .init();
}
