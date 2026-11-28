//! clap-based CLI for the `okiro` binary.

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use clap_complete::Shell;

const NAME: Option<&str> = option_env!("CARGO_PKG_NAME");
const AUTHOR: Option<&str> = option_env!("CARGO_PKG_AUTHORS");
const VERSION: Option<&str> = option_env!("CARGO_PKG_VERSION");
const ABOUT: Option<&str> = option_env!("CARGO_PKG_DESCRIPTION");

#[derive(Debug, Parser)]
#[command(
    name = NAME.unwrap_or("okiro"),
    author = AUTHOR.unwrap_or("Michał Czyż <mike@c2yz.com>"),
    version = VERSION.unwrap_or("unknown"),
    about = ABOUT.unwrap_or("okiro (起きろ) — remote computer wakeup / management / shutdown tool."),
    arg_required_else_help = true
)]
pub struct Cli {
    /// Config file (overrides `OKIRO_CONFIG` and the default location).
    #[arg(long, global = true, value_name = "PATH")]
    pub config: Option<PathBuf>,

    /// Print JSON (affects `list`, `ping` and `status`).
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Send Wake-on-LAN to a configured host.
    Wake {
        /// Host name as defined in `okiro.toml`.
        target: String,
    },
    /// Ping a configured host once (exit code 1 if it is down).
    Ping {
        /// Host name.
        target: String,
        /// Seconds to wait for a reply.
        #[arg(long, value_name = "SECS", default_value_t = 2, value_parser = clap::value_parser!(u64).range(1..))]
        timeout: u64,
    },
    /// Ping all configured hosts and show a status table.
    Status {
        /// Seconds to wait for each reply.
        #[arg(long, value_name = "SECS", default_value_t = 2, value_parser = clap::value_parser!(u64).range(1..))]
        timeout: u64,
    },
    /// Shut a host down over SSH (runs its `poweroff_cmd`).
    Poweroff {
        /// Host name.
        target: String,
        /// Do not ask for confirmation.
        #[arg(short, long)]
        yes: bool,
    },
    /// Open a host's web interface in the default browser.
    Browse {
        /// Host name.
        target: String,
    },
    /// Open an SSH session to a host, or run a command on it.
    Ssh {
        /// Host name.
        target: String,
        /// Remote command to run instead of an interactive shell.
        #[arg(last = true, value_name = "COMMAND")]
        command: Vec<String>,
    },
    /// List configured hosts.
    List {},
    /// Print a shell completion script to stdout.
    Completions {
        /// Target shell.
        shell: Shell,
    },
}
