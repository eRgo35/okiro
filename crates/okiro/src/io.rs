//! Default I/O implementations used by the `okiro` binary.
//!
//! These are deliberately tiny wrappers around `socket2`,
//! `webbrowser` and `std::process::Command`. Tests use fakes instead.

use std::net::{Ipv4Addr, SocketAddrV4};
use std::process::{Command, Stdio};
use std::time::Duration;

use okiro_core::host::MacAddr;
use okiro_core::io::{
    BrowserError, BrowserOpener, PingError, PingResult, Pinger, SshError, SshRunner, SshTarget,
    WolError, WolSender, parse_ping_latency,
};

/// Default `WolSender` backed by a `socket2` UDP socket with
/// `SO_BROADCAST` enabled. Sends to `255.255.255.255:9`, the canonical
/// WOL port.
pub struct UdpWolSender;

impl WolSender for UdpWolSender {
    fn send(&self, mac: MacAddr) -> Result<(), WolError> {
        let packet = build_magic_packet(mac.as_bytes());

        let socket = socket2::Socket::new(
            socket2::Domain::IPV4,
            socket2::Type::DGRAM,
            Some(socket2::Protocol::UDP),
        )
        .map_err(|e| WolError::Send(format!("socket new: {e}")))?;

        socket
            .set_broadcast(true)
            .map_err(|e| WolError::Send(format!("set_broadcast: {e}")))?;

        let target = SocketAddrV4::new(Ipv4Addr::BROADCAST, 9);
        socket
            .send_to(&packet, &socket2::SockAddr::from(target))
            .map_err(|e| WolError::Send(format!("send_to: {e}")))?;

        Ok(())
    }
}

/// `Pinger` that runs the system `ping` with a single probe.
pub struct SystemPinger;

impl Pinger for SystemPinger {
    fn ping(&self, host: &str, timeout: Duration) -> Result<PingResult, PingError> {
        let secs = timeout.as_secs().max(1).to_string();
        let mut cmd = Command::new("ping");
        if cfg!(windows) {
            cmd.args(["-n", "1", "-w", &timeout.as_millis().to_string()]);
        } else if cfg!(target_os = "macos") {
            cmd.args(["-c", "1", "-t", &secs]);
        } else {
            cmd.args(["-c", "1", "-W", &secs]);
        }
        // Untranslated output so the latency parser understands it.
        let output = cmd
            .arg(host)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .output()
            .map_err(|e| PingError::Other {
                host: host.to_owned(),
                message: format!("could not run ping: {e}"),
            })?;
        if !output.status.success() {
            return Err(PingError::Timeout {
                host: host.to_owned(),
                timeout_secs: timeout.as_secs(),
            });
        }
        Ok(PingResult {
            latency: parse_ping_latency(&String::from_utf8_lossy(&output.stdout)),
        })
    }
}

/// `SshRunner` that spawns the `ssh` binary with inherited stdio.
pub struct CommandSshRunner;

impl SshRunner for CommandSshRunner {
    fn run(&self, target: &SshTarget) -> Result<(), SshError> {
        let status = Command::new("ssh")
            .args(target.args())
            .status()
            .map_err(|e| SshError::Spawn(format!("could not run ssh: {e}")))?;
        if status.success() {
            return Ok(());
        }
        Err(match status.code() {
            Some(code) => SshError::Exit(code),
            None => SshError::Spawn("ssh was terminated by a signal".to_owned()),
        })
    }
}

/// `BrowserOpener` backed by the `webbrowser` crate.
pub struct WebBrowserOpener;

impl BrowserOpener for WebBrowserOpener {
    fn open(&self, url: &str) -> Result<(), BrowserError> {
        webbrowser::open(url).map_err(|e| BrowserError::Open {
            url: url.to_owned(),
            message: e.to_string(),
        })
    }
}

/// Construct a 102-byte WOL magic packet: 6 × 0xFF followed by the
/// 6-byte MAC repeated 16 times.
#[must_use]
pub fn build_magic_packet(mac: [u8; 6]) -> Vec<u8> {
    let mut packet = Vec::with_capacity(6 + 16 * 6);
    packet.extend_from_slice(&[0xFF; 6]);
    for _ in 0..16 {
        packet.extend_from_slice(&mac);
    }
    packet
}

#[cfg(test)]
#[allow(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn magic_packet_layout() {
        let mac = [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF];
        let pkt = build_magic_packet(mac);
        assert_eq!(pkt.len(), 102);
        assert!(pkt[..6].iter().all(|b| *b == 0xFF));
        for i in 0..16 {
            assert_eq!(&pkt[6 + i * 6..6 + (i + 1) * 6], &mac);
        }
    }
}
