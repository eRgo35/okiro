//! I/O trait definitions used by command implementations.
//!
//! All four external interactions (`WolSender`, `Pinger`, `SshRunner`,
//! `BrowserOpener`) are abstracted behind small traits so tests can
//! inject deterministic fakes (notably `MockWolSender`).
//!
//! The binary crate owns the production implementations (`socket2`
//! for WOL, the system `ping` and `ssh` binaries, `webbrowser` for
//! browse) and passes them into `okiro-core` command functions.

use std::time::Duration;

use crate::host::{Host, MacAddr};

/// Sends Wake-on-LAN magic packets.
pub trait WolSender {
    /// Send a single magic packet to the broadcast address
    /// `255.255.255.255:9`.
    ///
    /// # Errors
    ///
    /// Returns [`WolError::Send`] if the underlying socket fails.
    fn send(&self, mac: MacAddr) -> Result<(), WolError>;
}

/// Wake-on-LAN failure.
#[derive(Debug, thiserror::Error)]
pub enum WolError {
    /// Socket send failed.
    #[error("failed to send wake-on-lan packet: {0}")]
    Send(String),
}

/// Pings a host by name or IP.
///
/// `Sync` so `status` can ping all hosts concurrently.
pub trait Pinger: Sync {
    /// Send one ICMP echo and return the outcome.
    ///
    /// # Errors
    ///
    /// Returns [`PingError::Timeout`] if the host did not respond in
    /// `timeout`, or [`PingError::Other`] for transport-level errors.
    fn ping(&self, host: &str, timeout: Duration) -> Result<PingResult, PingError>;
}

/// Ping outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PingResult {
    /// Round-trip latency, or `None` if the reply carried none that
    /// could be parsed.
    pub latency: Option<Duration>,
}

/// Ping failure.
#[derive(Debug, thiserror::Error)]
pub enum PingError {
    /// No reply within the timeout window.
    #[error("ping to {host} timed out after {timeout_secs}s")]
    Timeout {
        /// Host that was pinged.
        host: String,
        /// Timeout window.
        timeout_secs: u64,
    },
    /// Any other failure.
    #[error("ping to {host} failed: {message}")]
    Other {
        /// Host that was pinged.
        host: String,
        /// Failure description.
        message: String,
    },
}

/// Parse round-trip latency from system `ping` output.
///
/// Understands the reply formats of Linux and macOS (`time=12.3 ms`)
/// and Windows (`time=12ms`, `time<1ms`; the latter yields 1 ms).
/// Returns `None` if no latency is found.
#[must_use]
pub fn parse_ping_latency(output: &str) -> Option<Duration> {
    let start = output.find("time=").or_else(|| output.find("time<"))? + "time=".len();
    let rest = &output[start..];
    let end = rest
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(rest.len());
    if !rest[end..].trim_start().starts_with("ms") {
        return None;
    }
    let ms: f64 = rest[..end].parse().ok()?;
    Duration::try_from_secs_f64(ms / 1000.0).ok()
}

/// Spawns an SSH connection.
pub trait SshRunner {
    /// Run `ssh` (or an equivalent) connecting to `target`, with
    /// inherited stdio.
    ///
    /// # Errors
    ///
    /// Returns [`SshError::Spawn`] if the binary cannot be started and
    /// [`SshError::Exit`] if it exits non-zero.
    fn run(&self, target: &SshTarget) -> Result<(), SshError>;
}

/// Parameters for an SSH invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshTarget {
    /// Hostname or IP.
    pub host: String,
    /// Optional user.
    pub user: Option<String>,
    /// Optional port. `ssh` defaults to 22.
    pub port: Option<u16>,
    /// Remote command; empty for an interactive session.
    pub command: Vec<String>,
    /// Force a remote TTY (`ssh -t`), e.g. so `sudo` can prompt.
    pub tty: bool,
}

impl SshTarget {
    /// Construct from the resolved `Host` entry.
    #[must_use]
    pub fn from_host(host: &Host, command: Vec<String>) -> Self {
        Self {
            host: host.address().to_owned(),
            user: host.ssh_user.clone(),
            port: host.ssh_port,
            command,
            tty: false,
        }
    }

    /// Arguments for the `ssh` binary:
    /// `[-t] [-p PORT] [USER@]HOST [command...]`.
    #[must_use]
    pub fn args(&self) -> Vec<String> {
        let mut args = Vec::with_capacity(4 + self.command.len());
        if self.tty {
            args.push("-t".to_owned());
        }
        if let Some(port) = self.port {
            args.push("-p".to_owned());
            args.push(port.to_string());
        }
        args.push(match &self.user {
            Some(user) => format!("{user}@{}", self.host),
            None => self.host.clone(),
        });
        args.extend(self.command.iter().cloned());
        args
    }
}

/// SSH runner failure.
#[derive(Debug, thiserror::Error)]
pub enum SshError {
    /// Spawning the SSH binary failed.
    #[error("ssh failed: {0}")]
    Spawn(String),
    /// SSH exited with a non-zero status code.
    #[error("ssh exited with status {0}")]
    Exit(i32),
}

/// Opens a URL in the user's default browser.
pub trait BrowserOpener {
    /// Open `url`.
    ///
    /// # Errors
    ///
    /// Returns [`BrowserError::Open`] on platform-level failure.
    fn open(&self, url: &str) -> Result<(), BrowserError>;
}

/// Browser-opener failure.
#[derive(Debug, thiserror::Error)]
pub enum BrowserError {
    /// The browser could not be launched.
    #[error("could not open url {url}: {message}")]
    Open {
        /// URL that failed.
        url: String,
        /// Reason.
        message: String,
    },
}

// ---------------------------------------------------------------------
// Mock implementations used by tests and as a documentation example of
// how to inject fakes. They live here so the library has zero binary
// dependencies; the binary crate composes its own production impls.
// ---------------------------------------------------------------------

/// Test-only `WolSender` that records calls and never touches a
/// socket.
#[derive(Debug, Default)]
pub struct MockWolSender {
    /// `Some(call)` after the first `send`, `None` initially.
    pub sent: std::sync::Mutex<Option<MacAddr>>,
}

impl WolSender for MockWolSender {
    fn send(&self, mac: MacAddr) -> Result<(), WolError> {
        *self
            .sent
            .lock()
            .map_err(|_| WolError::Send("mock mutex poisoned".into()))? = Some(mac);
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::disallowed_methods)]
mod tests {
    use super::*;

    fn ms(v: f64) -> Option<Duration> {
        Some(Duration::from_secs_f64(v / 1000.0))
    }

    #[test]
    fn parses_linux_reply() {
        let out = "PING 127.0.0.1 (127.0.0.1) 56(84) bytes of data.\n\
                   64 bytes from 127.0.0.1: icmp_seq=1 ttl=64 time=0.034 ms\n\
                   \n\
                   --- 127.0.0.1 ping statistics ---\n\
                   1 packets transmitted, 1 received, 0% packet loss, time 0ms\n\
                   rtt min/avg/max/mdev = 0.034/0.034/0.034/0.000 ms\n";
        assert_eq!(parse_ping_latency(out), ms(0.034));
    }

    #[test]
    fn parses_macos_reply() {
        let out = "PING 192.168.1.10 (192.168.1.10): 56 data bytes\n\
                   64 bytes from 192.168.1.10: icmp_seq=0 ttl=64 time=12.3 ms\n\
                   \n\
                   --- 192.168.1.10 ping statistics ---\n\
                   1 packets transmitted, 1 packets received, 0.0% packet loss\n\
                   round-trip min/avg/max/stddev = 12.300/12.300/12.300/0.000 ms\n";
        assert_eq!(parse_ping_latency(out), ms(12.3));
    }

    #[test]
    fn parses_windows_replies() {
        let out = "\r\nPinging 192.168.1.1 with 32 bytes of data:\r\n\
                   Reply from 192.168.1.1: bytes=32 time=12ms TTL=64\r\n\
                   \r\n\
                   Ping statistics for 192.168.1.1:\r\n\
                   \x20   Packets: Sent = 1, Received = 1, Lost = 0 (0% loss),\r\n";
        assert_eq!(parse_ping_latency(out), ms(12.0));
        assert_eq!(
            parse_ping_latency("Reply from 127.0.0.1: bytes=32 time<1ms TTL=128"),
            ms(1.0)
        );
    }

    #[test]
    fn unparseable_output_is_none() {
        assert_eq!(parse_ping_latency(""), None);
        assert_eq!(
            parse_ping_latency("1 packets transmitted, 1 received, time 0ms"),
            None
        );
        assert_eq!(parse_ping_latency("Antwort von 10.0.0.1: Zeit=3ms"), None);
        assert_eq!(parse_ping_latency("time=abc ms"), None);
    }

    fn target(user: Option<&str>, port: Option<u16>, command: &[&str]) -> SshTarget {
        SshTarget {
            host: "10.0.0.5".into(),
            user: user.map(Into::into),
            port,
            command: command.iter().map(|s| (*s).to_owned()).collect(),
            tty: false,
        }
    }

    #[test]
    fn ssh_args_compose_user_port_and_command() {
        assert_eq!(target(None, None, &[]).args(), ["10.0.0.5"]);
        assert_eq!(target(Some("mike"), None, &[]).args(), ["mike@10.0.0.5"]);
        assert_eq!(
            target(Some("mike"), Some(2222), &["uname", "-a"]).args(),
            ["-p", "2222", "mike@10.0.0.5", "uname", "-a"]
        );
        assert_eq!(target(None, Some(22), &[]).args(), ["-p", "22", "10.0.0.5"]);
    }
}
