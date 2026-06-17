use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::config::DEFAULT_CONFIG_PATH;
use crate::token::DEFAULT_TOKEN_PATH;

#[derive(Parser, Debug)]
#[command(name = "bgmctl", about = "Spotify BGM controller for systemd")]
pub struct Cli {
    /// Path to config file
    #[arg(long, default_value = DEFAULT_CONFIG_PATH)]
    pub config: PathBuf,

    /// Path to token file
    #[arg(long, default_value = DEFAULT_TOKEN_PATH)]
    pub token: PathBuf,

    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// OAuth authentication
    Auth {
        #[command(subcommand)]
        command: AuthCommands,
    },

    /// List playlists
    Playlists,

    /// List Spotify Connect devices
    Devices,

    /// Start playback
    Start {
        /// Only play if within the configured schedule window
        #[arg(long)]
        scheduled: bool,
    },

    /// Stop playback
    Stop {
        /// Run in scheduled (safety) mode
        #[arg(long)]
        scheduled: bool,
    },

    /// Show current playback status
    Status,

    /// Manage systemd units
    Systemd {
        #[command(subcommand)]
        command: SystemdCommands,
    },
}

#[derive(Subcommand, Debug)]
pub enum AuthCommands {
    /// Login via OAuth PKCE flow
    Login,
}

#[derive(Subcommand, Debug)]
pub enum SystemdCommands {
    /// Install systemd unit and timer files
    Install,
}
