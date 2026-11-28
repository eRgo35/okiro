//! Command implementations for `okiro`.
//!
//! Each public function takes:
//!   * the `target` host name passed on the CLI (where relevant),
//!   * a `&Config` (for host lookup),
//!   * `&dyn Trait` I/O handles, so tests can inject fakes.

use std::thread;
use std::time::Duration;

use crate::config::Config;
use crate::error::CoreError;
use crate::host::{Host, MacAddr};
use crate::io::{BrowserOpener, PingError, Pinger, SshRunner, SshTarget, WolSender};

/// Command run by [`poweroff`] when a host sets no `poweroff_cmd`.
pub const DEFAULT_POWEROFF_CMD: &str = "sudo shutdown -h now";

/// Reachability of one host, as reported by [`ping`] and [`status`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostStatus {
    /// Host name from the config.
    pub name: String,
    /// Address that was pinged (see [`Host::address`]).
    pub address: String,
    /// Whether the host answered.
    pub up: bool,
    /// Round-trip latency, if the host answered and it could be parsed.
    pub latency: Option<Duration>,
}

impl HostStatus {
    fn new(host: &Host, up: bool, latency: Option<Duration>) -> Self {
        Self {
            name: host.name.clone(),
            address: host.address().to_owned(),
            up,
            latency,
        }
    }
}

/// Send a Wake-on-LAN magic packet to the named host and return the
/// MAC it was sent to.
///
/// # Errors
///
/// Returns [`CoreError::Host`] if the name does not match a configured
/// host, or any error returned by [`WolSender::send`].
pub fn wake(target: &str, cfg: &Config, wol: &dyn WolSender) -> Result<MacAddr, CoreError> {
    let host = cfg.resolve(target)?;
    wol.send(host.mac)?;
    Ok(host.mac)
}

/// Ping a configured host once. A timeout means the host is down.
///
/// # Errors
///
/// Returns [`CoreError::Host`] for an unknown host, or
/// [`CoreError::Ping`] if the ping itself could not be performed.
pub fn ping(
    target: &str,
    cfg: &Config,
    pinger: &dyn Pinger,
    timeout: Duration,
) -> Result<HostStatus, CoreError> {
    let host = cfg.resolve(target)?;
    match pinger.ping(host.address(), timeout) {
        Ok(res) => Ok(HostStatus::new(host, true, res.latency)),
        Err(PingError::Timeout { .. }) => Ok(HostStatus::new(host, false, None)),
        Err(err) => Err(err.into()),
    }
}

/// Ping all configured hosts concurrently. Any ping failure counts as
/// down. Rows are in config order.
#[must_use]
pub fn status(cfg: &Config, pinger: &dyn Pinger, timeout: Duration) -> Vec<HostStatus> {
    let probe = |host: &Host| match pinger.ping(host.address(), timeout) {
        Ok(res) => HostStatus::new(host, true, res.latency),
        Err(_) => HostStatus::new(host, false, None),
    };
    thread::scope(|s| {
        let handles: Vec<_> = cfg
            .hosts()
            .iter()
            .map(|host| s.spawn(move || probe(host)))
            .collect();
        cfg.hosts()
            .iter()
            .zip(handles)
            .map(|(host, handle)| {
                handle
                    .join()
                    .unwrap_or_else(|_| HostStatus::new(host, false, None))
            })
            .collect()
    })
}

/// Open the host's web interface: its `url`, or `http://{address}`.
///
/// # Errors
///
/// Returns [`CoreError::Host`] for an unknown host, or
/// [`CoreError::Browser`] if the browser could not be opened.
pub fn browse(target: &str, cfg: &Config, browser: &dyn BrowserOpener) -> Result<(), CoreError> {
    let host = cfg.resolve(target)?;
    let url = host
        .url
        .clone()
        .unwrap_or_else(|| format!("http://{}", host.address()));
    browser.open(&url)?;
    Ok(())
}

/// Open an SSH session, or run `command` remotely if it is non-empty.
///
/// # Errors
///
/// Returns [`CoreError::Host`] for an unknown host, or
/// [`CoreError::Ssh`] if ssh fails to start or exits non-zero.
pub fn ssh(
    target: &str,
    cfg: &Config,
    command: Vec<String>,
    runner: &dyn SshRunner,
) -> Result<(), CoreError> {
    let host = cfg.resolve(target)?;
    runner.run(&SshTarget::from_host(host, command))?;
    Ok(())
}

/// Run the host's `poweroff_cmd` (default [`DEFAULT_POWEROFF_CMD`])
/// over SSH. Confirmation is the caller's job.
///
/// # Errors
///
/// Returns [`CoreError::Host`] for an unknown host, or
/// [`CoreError::Ssh`] if ssh fails to start or exits non-zero.
pub fn poweroff(target: &str, cfg: &Config, runner: &dyn SshRunner) -> Result<(), CoreError> {
    let host = cfg.resolve(target)?;
    let cmd = host.poweroff_cmd.as_deref().unwrap_or(DEFAULT_POWEROFF_CMD);
    // `-t` so `sudo` can ask for a password.
    let mut ssh = SshTarget::from_host(host, vec![cmd.to_owned()]);
    ssh.tty = true;
    runner.run(&ssh)?;
    Ok(())
}

/// All configured hosts, in config order.
#[must_use]
pub fn list(cfg: &Config) -> &[Host] {
    cfg.hosts()
}

#[cfg(test)]
#[allow(clippy::disallowed_methods)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use super::*;
    use crate::host::HostError;
    use crate::io::{BrowserError, MockWolSender, PingResult, SshError};

    const CFG: &str = r#"
        [[hosts]]
        name = "media01"
        mac  = "aa:bb:cc:dd:ee:01"
        host = "10.0.0.1"
        ssh_user = "mike"
        ssh_port = 2222

        [[hosts]]
        name = "nas"
        mac  = "aa:bb:cc:dd:ee:02"
        url  = "https://nas.lan:5001"
        poweroff_cmd = "systemctl poweroff"

        [[hosts]]
        name = "pi"
        mac  = "aa:bb:cc:dd:ee:03"
        host = "10.0.0.3"
    "#;

    fn cfg() -> Config {
        Config::from_toml_str(CFG).unwrap()
    }

    fn is_not_found(err: &CoreError) -> bool {
        matches!(err, CoreError::Host(HostError::NotFound { name }) if name == "ghost")
    }

    enum Answer {
        Up(Option<Duration>),
        Fail,
    }

    /// Answers per address; unknown addresses time out.
    #[derive(Default)]
    struct FakePinger {
        answers: HashMap<&'static str, Answer>,
        asked: Mutex<Vec<String>>,
    }

    impl FakePinger {
        fn with(mut self, addr: &'static str, answer: Answer) -> Self {
            self.answers.insert(addr, answer);
            self
        }
    }

    impl Pinger for FakePinger {
        fn ping(&self, host: &str, timeout: Duration) -> Result<PingResult, PingError> {
            self.asked.lock().unwrap().push(host.to_owned());
            match self.answers.get(host) {
                Some(Answer::Up(latency)) => Ok(PingResult { latency: *latency }),
                Some(Answer::Fail) => Err(PingError::Other {
                    host: host.to_owned(),
                    message: "boom".into(),
                }),
                None => Err(PingError::Timeout {
                    host: host.to_owned(),
                    timeout_secs: timeout.as_secs(),
                }),
            }
        }
    }

    #[derive(Default)]
    struct FakeSsh {
        targets: Mutex<Vec<SshTarget>>,
        exit: Option<i32>,
    }

    impl SshRunner for FakeSsh {
        fn run(&self, target: &SshTarget) -> Result<(), SshError> {
            self.targets.lock().unwrap().push(target.clone());
            self.exit.map_or(Ok(()), |code| Err(SshError::Exit(code)))
        }
    }

    #[derive(Default)]
    struct FakeBrowser {
        urls: Mutex<Vec<String>>,
    }

    impl BrowserOpener for FakeBrowser {
        fn open(&self, url: &str) -> Result<(), BrowserError> {
            self.urls.lock().unwrap().push(url.to_owned());
            Ok(())
        }
    }

    const T: Duration = Duration::from_secs(2);

    #[test]
    fn wake_sends_mac() {
        let wol = MockWolSender::default();
        let mac = wake("nas", &cfg(), &wol).unwrap();
        assert_eq!(mac.to_string(), "AA:BB:CC:DD:EE:02");
        assert_eq!(*wol.sent.lock().unwrap(), Some(mac));
    }

    #[test]
    fn wake_unknown_host() {
        let wol = MockWolSender::default();
        assert!(is_not_found(&wake("ghost", &cfg(), &wol).unwrap_err()));
        assert!(wol.sent.lock().unwrap().is_none());
    }

    #[test]
    fn ping_up_reports_latency() {
        let latency = Some(Duration::from_millis(12));
        let pinger = FakePinger::default().with("10.0.0.1", Answer::Up(latency));
        let st = ping("media01", &cfg(), &pinger, T).unwrap();
        assert_eq!(
            st,
            HostStatus {
                name: "media01".into(),
                address: "10.0.0.1".into(),
                up: true,
                latency,
            }
        );
    }

    #[test]
    fn ping_timeout_is_down() {
        let st = ping("pi", &cfg(), &FakePinger::default(), T).unwrap();
        assert!(!st.up);
        assert_eq!(st.latency, None);
    }

    #[test]
    fn ping_other_failure_is_error() {
        let pinger = FakePinger::default().with("10.0.0.3", Answer::Fail);
        let err = ping("pi", &cfg(), &pinger, T).unwrap_err();
        assert!(matches!(err, CoreError::Ping(PingError::Other { .. })));
    }

    #[test]
    fn ping_falls_back_to_name() {
        let pinger = FakePinger::default().with("nas", Answer::Up(None));
        let st = ping("nas", &cfg(), &pinger, T).unwrap();
        assert!(st.up);
        assert_eq!(st.address, "nas");
        assert_eq!(*pinger.asked.lock().unwrap(), ["nas"]);
    }

    #[test]
    fn ping_unknown_host() {
        let pinger = FakePinger::default();
        assert!(is_not_found(
            &ping("ghost", &cfg(), &pinger, T).unwrap_err()
        ));
        assert!(pinger.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn status_pings_every_host_in_order() {
        let pinger = FakePinger::default()
            .with("10.0.0.1", Answer::Up(Some(Duration::from_millis(3))))
            .with("10.0.0.3", Answer::Fail);
        let rows = status(&cfg(), &pinger, T);
        let summary: Vec<_> = rows
            .iter()
            .map(|r| (r.name.as_str(), r.address.as_str(), r.up))
            .collect();
        assert_eq!(
            summary,
            [
                ("media01", "10.0.0.1", true),
                ("nas", "nas", false),
                ("pi", "10.0.0.3", false),
            ]
        );
        assert_eq!(rows[0].latency, Some(Duration::from_millis(3)));
        assert_eq!(pinger.asked.lock().unwrap().len(), 3);
    }

    #[test]
    fn browse_uses_configured_url() {
        let browser = FakeBrowser::default();
        browse("nas", &cfg(), &browser).unwrap();
        assert_eq!(*browser.urls.lock().unwrap(), ["https://nas.lan:5001"]);
    }

    #[test]
    fn browse_defaults_to_http_host() {
        let browser = FakeBrowser::default();
        browse("pi", &cfg(), &browser).unwrap();
        assert_eq!(*browser.urls.lock().unwrap(), ["http://10.0.0.3"]);
    }

    #[test]
    fn browse_default_falls_back_to_name() {
        let cfg = Config::from_toml_str(
            r#"
                [[hosts]]
                name = "router"
                mac  = "aa:bb:cc:dd:ee:ff"
            "#,
        )
        .unwrap();
        let browser = FakeBrowser::default();
        browse("router", &cfg, &browser).unwrap();
        assert_eq!(*browser.urls.lock().unwrap(), ["http://router"]);
    }

    #[test]
    fn browse_unknown_host() {
        let browser = FakeBrowser::default();
        assert!(is_not_found(
            &browse("ghost", &cfg(), &browser).unwrap_err()
        ));
        assert!(browser.urls.lock().unwrap().is_empty());
    }

    #[test]
    fn ssh_composes_user_port_and_command() {
        let runner = FakeSsh::default();
        ssh("media01", &cfg(), vec!["uptime".into()], &runner).unwrap();
        assert_eq!(
            *runner.targets.lock().unwrap(),
            [SshTarget {
                host: "10.0.0.1".into(),
                user: Some("mike".into()),
                port: Some(2222),
                command: vec!["uptime".into()],
                tty: false,
            }]
        );
    }

    #[test]
    fn ssh_falls_back_to_name_without_user_or_port() {
        let runner = FakeSsh::default();
        ssh("nas", &cfg(), Vec::new(), &runner).unwrap();
        let targets = runner.targets.lock().unwrap();
        assert_eq!(targets[0].args(), ["nas"]);
    }

    #[test]
    fn ssh_non_zero_exit_is_error() {
        let runner = FakeSsh {
            exit: Some(255),
            ..FakeSsh::default()
        };
        let err = ssh("pi", &cfg(), Vec::new(), &runner).unwrap_err();
        assert!(matches!(err, CoreError::Ssh(SshError::Exit(255))));
    }

    #[test]
    fn ssh_unknown_host() {
        let runner = FakeSsh::default();
        assert!(is_not_found(
            &ssh("ghost", &cfg(), Vec::new(), &runner).unwrap_err()
        ));
        assert!(runner.targets.lock().unwrap().is_empty());
    }

    #[test]
    fn poweroff_runs_default_command() {
        let runner = FakeSsh::default();
        poweroff("media01", &cfg(), &runner).unwrap();
        assert_eq!(
            runner.targets.lock().unwrap()[0].args(),
            ["-t", "-p", "2222", "mike@10.0.0.1", "sudo shutdown -h now"]
        );
    }

    #[test]
    fn poweroff_runs_configured_command() {
        let runner = FakeSsh::default();
        poweroff("nas", &cfg(), &runner).unwrap();
        assert_eq!(
            runner.targets.lock().unwrap()[0].command,
            ["systemctl poweroff"]
        );
    }

    #[test]
    fn poweroff_unknown_host() {
        let runner = FakeSsh::default();
        assert!(is_not_found(
            &poweroff("ghost", &cfg(), &runner).unwrap_err()
        ));
        assert!(runner.targets.lock().unwrap().is_empty());
    }

    #[test]
    fn list_returns_hosts_in_order() {
        let cfg = cfg();
        let names: Vec<_> = list(&cfg).iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, ["media01", "nas", "pi"]);
    }
}
