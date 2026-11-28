//! `okiro-core` — core library: configuration, host resolution, and
//! trait-based I/O for okiro. The binary crate `okiro` is a thin
//! clap-based wrapper around the public items re-exported here.
//!
//! Commands (`wake`, `ping`, `status`, `list`, `browse`, `ssh`,
//! `poweroff`) live in [`commands`] and take their I/O through the
//! traits in [`io`], so they can be tested with fakes.

#![deny(missing_docs)]
#![deny(rust_2018_idioms)]

pub mod commands;
pub mod config;
pub mod error;
pub mod host;
pub mod io;

pub use config::{Config, default_path};
pub use error::CoreError;
pub use host::{Host, HostError};
pub use io::{
    BrowserError, BrowserOpener, MockWolSender, PingError, PingResult, Pinger, SshError, SshRunner,
    SshTarget, WolError, WolSender,
};
