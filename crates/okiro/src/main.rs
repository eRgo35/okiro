use std::error::Error;
use std::ffi::OsString;
use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{CommandFactory, Parser};
use serde_json::{Map, Value};

use okiro_core::commands::{self, HostStatus};
use okiro_core::{BrowserOpener, Config, CoreError, Pinger, SshError, SshRunner, WolSender};

mod cli;
mod io;

use cli::{Cli, Commands};

/// Production or fake I/O handed to [`run_with`].
pub struct Io<'a> {
    pub wol: &'a dyn WolSender,
    pub pinger: &'a dyn Pinger,
    pub ssh: &'a dyn SshRunner,
    pub browser: &'a dyn BrowserOpener,
}

/// Resolve the config path: `--config`, then `OKIRO_CONFIG` (if
/// non-empty), then [`okiro_core::default_path`].
fn config_path(flag: Option<PathBuf>, env: Option<OsString>) -> Option<PathBuf> {
    flag.or_else(|| env.filter(|v| !v.is_empty()).map(PathBuf::from))
        .or_else(okiro_core::default_path)
}

/// Inner entry point that the tests drive directly. Returns the
/// process exit code.
pub fn run_with(
    cli: Cli,
    env_config: Option<OsString>,
    io: &Io<'_>,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> Result<u8, Box<dyn Error>> {
    let json = cli.json;
    let load = || -> Result<Config, Box<dyn Error>> {
        let path = config_path(cli.config.clone(), env_config).ok_or(
            "could not determine the default config location; pass --config <PATH> or set OKIRO_CONFIG",
        )?;
        Ok(Config::load(path)?)
    };
    match cli.command {
        Commands::Completions { shell } => {
            clap_complete::generate(shell, &mut Cli::command(), "okiro", out);
        }
        Commands::Wake { target } => {
            let mac = commands::wake(&target, &load()?, io.wol)?;
            writeln!(out, "{} magic packet sent to {target} ({mac})", ok())?;
        }
        Commands::Ping { target, timeout } => {
            let st = commands::ping(&target, &load()?, io.pinger, Duration::from_secs(timeout))?;
            if json {
                writeln!(out, "{}", status_json(&st))?;
            } else if st.up {
                let latency = st.latency.map(|d| format!(" ({})", ms(d)));
                writeln!(
                    out,
                    "{} {target} is up{}",
                    ok(),
                    latency.unwrap_or_default()
                )?;
            } else {
                writeln!(out, "{} {target} is down", fail())?;
            }
            return Ok(if st.up { 0 } else { 1 });
        }
        Commands::Status { timeout } => {
            let rows = commands::status(&load()?, io.pinger, Duration::from_secs(timeout));
            if json {
                let rows: Vec<Value> = rows.iter().map(status_json).collect();
                writeln!(out, "{}", Value::Array(rows))?;
            } else {
                write_status_table(out, &rows)?;
            }
        }
        Commands::List {} => {
            let cfg = load()?;
            if json {
                let hosts: Vec<Value> = commands::list(&cfg)
                    .iter()
                    .map(|h| {
                        object([
                            ("name", h.name.clone().into()),
                            ("mac", h.mac.to_string().into()),
                            ("host", h.host.clone().into()),
                            ("url", h.url.clone().into()),
                            ("ssh_user", h.ssh_user.clone().into()),
                            ("ssh_port", h.ssh_port.into()),
                        ])
                    })
                    .collect();
                writeln!(out, "{}", Value::Array(hosts))?;
            } else {
                for host in commands::list(&cfg) {
                    writeln!(out, "{}", host.name)?;
                }
            }
        }
        Commands::Browse { target } => commands::browse(&target, &load()?, io.browser)?,
        Commands::Ssh { target, command } => commands::ssh(&target, &load()?, command, io.ssh)?,
        Commands::Poweroff { target, yes } => {
            let cfg = load()?;
            cfg.resolve(&target)?;
            if !yes && !confirm(&format!("Power off {target}?"), input, out)? {
                writeln!(out, "aborted")?;
                return Ok(1);
            }
            commands::poweroff(&target, &cfg, io.ssh)?;
            writeln!(out, "{} poweroff command sent to {target}", ok())?;
        }
    }
    Ok(0)
}

/// Ask a `[y/N]` question; only `y`/`yes` (any case) confirms.
fn confirm(
    question: &str,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> Result<bool, Box<dyn Error>> {
    write!(out, "{question} [y/N] ")?;
    out.flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    let answer = answer.trim().to_ascii_lowercase();
    Ok(answer == "y" || answer == "yes")
}

/// `mark` in bold `color` (ANSI code) when `tty`, plain otherwise.
fn paint(mark: &str, color: u8, tty: bool) -> String {
    if tty {
        format!("\x1b[1;{color}m{mark}\x1b[0m")
    } else {
        mark.to_owned()
    }
}

fn ok() -> String {
    paint("✔", 32, std::io::stdout().is_terminal())
}

fn fail() -> String {
    paint("✖", 31, std::io::stdout().is_terminal())
}

fn ms(d: Duration) -> String {
    format!("{:.1} ms", d.as_secs_f64() * 1000.0)
}

/// JSON object from fields. (`serde_json::json!` expands to an
/// `unwrap`, which clippy.toml disallows.)
fn object<const N: usize>(fields: [(&str, Value); N]) -> Value {
    Value::Object(Map::from_iter(
        fields.map(|(key, value)| (key.to_owned(), value)),
    ))
}

fn status_json(st: &HostStatus) -> Value {
    object([
        ("name", st.name.clone().into()),
        ("address", st.address.clone().into()),
        ("state", (if st.up { "up" } else { "down" }).into()),
        (
            "latency_ms",
            st.latency.map(|d| d.as_secs_f64() * 1000.0).into(),
        ),
    ])
}

fn write_status_table(out: &mut dyn Write, rows: &[HostStatus]) -> std::io::Result<()> {
    let mut table = vec![["NAME", "ADDRESS", "STATE", "LATENCY"].map(String::from)];
    table.extend(rows.iter().map(|r| {
        [
            r.name.clone(),
            r.address.clone(),
            (if r.up { "up" } else { "down" }).to_owned(),
            r.latency.map_or_else(|| "-".to_owned(), ms),
        ]
    }));
    let mut widths = [0usize; 4];
    for row in &table {
        for (w, cell) in widths.iter_mut().zip(row) {
            *w = (*w).max(cell.chars().count());
        }
    }
    for row in &table {
        let line: Vec<String> = row
            .iter()
            .zip(widths)
            .map(|(cell, w)| format!("{cell:<w$}"))
            .collect();
        writeln!(out, "{}", line.join("  ").trim_end())?;
    }
    Ok(())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let io = Io {
        wol: &io::UdpWolSender,
        pinger: &io::SystemPinger,
        ssh: &io::CommandSshRunner,
        browser: &io::WebBrowserOpener,
    };
    let env_config = std::env::var_os("OKIRO_CONFIG");
    let mut input = std::io::stdin().lock();
    let mut out = std::io::stdout().lock();
    match run_with(cli, env_config, &io, &mut input, &mut out) {
        Ok(code) => ExitCode::from(code),
        Err(err) => {
            eprintln!(
                "{} {}",
                paint("✖", 31, std::io::stderr().is_terminal()),
                err
            );
            // Propagate the remote exit status of `okiro ssh`.
            match err.downcast_ref::<CoreError>() {
                Some(CoreError::Ssh(SshError::Exit(code))) => {
                    ExitCode::from(u8::try_from(*code).unwrap_or(1))
                }
                _ => ExitCode::from(1),
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::disallowed_methods)]
mod tests {
    use std::path::Path;
    use std::sync::Mutex;

    use okiro_core::io::{BrowserError, MockWolSender, PingError, PingResult, SshTarget};

    use super::*;
    use serde_json::json;

    /// `nas` answers with 12.3 ms, everything else times out.
    struct FakePinger;

    impl Pinger for FakePinger {
        fn ping(&self, host: &str, timeout: Duration) -> Result<PingResult, PingError> {
            if host == "10.0.0.2" {
                Ok(PingResult {
                    latency: Some(Duration::from_micros(12_300)),
                })
            } else {
                Err(PingError::Timeout {
                    host: host.to_owned(),
                    timeout_secs: timeout.as_secs(),
                })
            }
        }
    }

    #[derive(Default)]
    struct FakeSsh(Mutex<Vec<SshTarget>>);

    impl SshRunner for FakeSsh {
        fn run(&self, target: &SshTarget) -> Result<(), SshError> {
            self.0.lock().unwrap().push(target.clone());
            Ok(())
        }
    }

    struct NoBrowser;

    impl BrowserOpener for NoBrowser {
        fn open(&self, url: &str) -> Result<(), BrowserError> {
            panic!("tests must not open a browser ({url})");
        }
    }

    #[derive(Default)]
    struct Fakes {
        wol: MockWolSender,
        ssh: FakeSsh,
    }

    struct Output {
        code: u8,
        stdout: String,
    }

    const CFG: &str = r#"
        [[hosts]]
        name = "laptop"
        mac  = "aa:bb:cc:dd:ee:ff"

        [[hosts]]
        name = "nas"
        mac  = "11:22:33:44:55:66"
        host = "10.0.0.2"
        url  = "https://nas.lan"
        ssh_user = "mike"
        ssh_port = 2222
    "#;

    fn unique_tmp(label: &str) -> PathBuf {
        let pid = std::process::id();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("okiro-test-{label}-{pid}-{nanos}"))
    }

    /// Run `okiro --config <tmp> <args>` against fakes with `stdin`.
    fn run(fakes: &Fakes, args: &[&str], stdin: &str) -> Result<Output, Box<dyn Error>> {
        let dir = unique_tmp(args[0]);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("okiro.toml");
        std::fs::write(&cfg_path, CFG).unwrap();
        let result = run_at(fakes, &cfg_path, args, stdin);
        let _ = std::fs::remove_dir_all(&dir);
        result
    }

    fn run_at(
        fakes: &Fakes,
        cfg_path: &Path,
        args: &[&str],
        stdin: &str,
    ) -> Result<Output, Box<dyn Error>> {
        let mut argv = vec!["okiro", "--config", cfg_path.to_str().unwrap()];
        argv.extend_from_slice(args);
        let io = Io {
            wol: &fakes.wol,
            pinger: &FakePinger,
            ssh: &fakes.ssh,
            browser: &NoBrowser,
        };
        let mut out = Vec::new();
        let code = run_with(
            Cli::parse_from(argv),
            None,
            &io,
            &mut stdin.as_bytes(),
            &mut out,
        )?;
        Ok(Output {
            code,
            stdout: String::from_utf8(out).unwrap(),
        })
    }

    fn parse(args: &[&str]) -> Cli {
        Cli::try_parse_from(args).unwrap()
    }

    #[test]
    fn parses_poweroff_name() {
        let cli = parse(&["okiro", "poweroff", "nas", "-y"]);
        assert!(
            matches!(cli.command, Commands::Poweroff { ref target, yes: true } if target == "nas")
        );
        assert!(Cli::try_parse_from(["okiro", "power-off", "nas"]).is_err());
    }

    #[test]
    fn parses_ssh_trailing_command() {
        let cli = parse(&["okiro", "ssh", "nas", "--", "uname", "-a"]);
        assert!(
            matches!(cli.command, Commands::Ssh { ref command, .. } if command == &["uname", "-a"])
        );
        let cli = parse(&["okiro", "ssh", "nas"]);
        assert!(matches!(cli.command, Commands::Ssh { ref command, .. } if command.is_empty()));
    }

    #[test]
    fn global_flags_in_any_position() {
        for argv in [
            &["okiro", "--json", "--config", "x.toml", "status"][..],
            &["okiro", "status", "--json", "--config", "x.toml"],
            &["okiro", "--config", "x.toml", "status", "--json"],
        ] {
            let cli = parse(argv);
            assert!(cli.json, "{argv:?}");
            assert_eq!(cli.config, Some(PathBuf::from("x.toml")), "{argv:?}");
        }
    }

    #[test]
    fn timeout_defaults_and_rejects_zero() {
        assert!(matches!(
            parse(&["okiro", "status"]).command,
            Commands::Status { timeout: 2 }
        ));
        assert!(matches!(
            parse(&["okiro", "ping", "nas", "--timeout", "5"]).command,
            Commands::Ping { timeout: 5, .. }
        ));
        assert!(Cli::try_parse_from(["okiro", "ping", "nas", "--timeout", "0"]).is_err());
    }

    #[test]
    fn config_flag_beats_env_beats_default() {
        let flag = Some(PathBuf::from("/flag.toml"));
        let env = Some(OsString::from("/env.toml"));
        assert_eq!(
            config_path(flag, env.clone()),
            Some(PathBuf::from("/flag.toml"))
        );
        assert_eq!(config_path(None, env), Some(PathBuf::from("/env.toml")));
        assert_eq!(config_path(None, None), okiro_core::default_path());
        assert_eq!(
            config_path(None, Some(OsString::new())),
            okiro_core::default_path()
        );
    }

    #[test]
    fn missing_config_names_path() {
        let path = unique_tmp("missing").join("okiro.toml");
        let err = run_at(&Fakes::default(), &path, &["list"], "")
            .err()
            .unwrap();
        assert!(err.to_string().contains(path.to_str().unwrap()), "{err}");
    }

    #[test]
    fn wake_sends_to_resolved_mac() {
        let fakes = Fakes::default();
        let out = run(&fakes, &["wake", "laptop"], "").unwrap();
        assert_eq!(out.code, 0);
        assert!(
            out.stdout
                .contains("magic packet sent to laptop (AA:BB:CC:DD:EE:FF)")
        );
        let sent = fakes.wol.sent.lock().unwrap().unwrap();
        assert_eq!(sent.to_string(), "AA:BB:CC:DD:EE:FF");
    }

    #[test]
    fn wake_unknown_host_errors() {
        let fakes = Fakes::default();
        let err = run(&fakes, &["wake", "no-such-host"], "").err().unwrap();
        assert!(err.to_string().contains("no-such-host"));
        assert!(
            fakes.wol.sent.lock().unwrap().is_none(),
            "WOL must not be sent"
        );
    }

    #[test]
    fn list_plain_prints_names() {
        let out = run(&Fakes::default(), &["list"], "").unwrap();
        assert_eq!(out.stdout, "laptop\nnas\n");
    }

    #[test]
    fn list_json_shape() {
        let out = run(&Fakes::default(), &["list", "--json"], "").unwrap();
        let v: Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(
            v,
            json!([
                {"name": "laptop", "mac": "AA:BB:CC:DD:EE:FF", "host": null,
                 "url": null, "ssh_user": null, "ssh_port": null},
                {"name": "nas", "mac": "11:22:33:44:55:66", "host": "10.0.0.2",
                 "url": "https://nas.lan", "ssh_user": "mike", "ssh_port": 2222},
            ])
        );
    }

    #[test]
    fn status_json_shape_and_exit_zero() {
        let out = run(&Fakes::default(), &["--json", "status"], "").unwrap();
        assert_eq!(out.code, 0);
        let v: Value = serde_json::from_str(&out.stdout).unwrap();
        let rows = v.as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0],
            json!({"name": "laptop", "address": "laptop", "state": "down", "latency_ms": null})
        );
        assert_eq!(rows[1]["name"], "nas");
        assert_eq!(rows[1]["address"], "10.0.0.2");
        assert_eq!(rows[1]["state"], "up");
        assert!((rows[1]["latency_ms"].as_f64().unwrap() - 12.3).abs() < 1e-9);
    }

    #[test]
    fn status_table_is_aligned() {
        let out = run(&Fakes::default(), &["status"], "").unwrap();
        assert_eq!(out.code, 0);
        assert_eq!(
            out.stdout,
            "NAME    ADDRESS   STATE  LATENCY\n\
             laptop  laptop    down   -\n\
             nas     10.0.0.2  up     12.3 ms\n"
        );
    }

    #[test]
    fn ping_up_and_down() {
        let up = run(&Fakes::default(), &["ping", "nas"], "").unwrap();
        assert_eq!(up.code, 0);
        assert!(up.stdout.contains("nas is up (12.3 ms)"), "{}", up.stdout);
        let down = run(&Fakes::default(), &["ping", "laptop"], "").unwrap();
        assert_eq!(down.code, 1);
        assert!(down.stdout.contains("laptop is down"), "{}", down.stdout);
    }

    #[test]
    fn ping_json() {
        let out = run(&Fakes::default(), &["ping", "laptop", "--json"], "").unwrap();
        assert_eq!(out.code, 1);
        let v: Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(v["state"], "down");
    }

    #[test]
    fn ssh_passes_command() {
        let fakes = Fakes::default();
        run(&fakes, &["ssh", "nas", "--", "uptime"], "").unwrap();
        let targets = fakes.ssh.0.lock().unwrap();
        assert_eq!(targets[0].args(), ["-p", "2222", "mike@10.0.0.2", "uptime"]);
    }

    #[test]
    fn poweroff_declined_does_nothing() {
        for answer in ["n\n", "\n", ""] {
            let fakes = Fakes::default();
            let out = run(&fakes, &["poweroff", "nas"], answer).unwrap();
            assert_eq!(out.code, 1);
            assert!(
                out.stdout.starts_with("Power off nas? [y/N] "),
                "{}",
                out.stdout
            );
            assert!(fakes.ssh.0.lock().unwrap().is_empty(), "{answer:?}");
        }
    }

    #[test]
    fn poweroff_accepted_runs_default_command() {
        let fakes = Fakes::default();
        let out = run(&fakes, &["poweroff", "nas"], "Y\n").unwrap();
        assert_eq!(out.code, 0);
        let targets = fakes.ssh.0.lock().unwrap();
        assert_eq!(targets[0].command, ["sudo shutdown -h now"]);
    }

    #[test]
    fn poweroff_yes_skips_prompt() {
        let fakes = Fakes::default();
        let out = run(&fakes, &["poweroff", "-y", "nas"], "").unwrap();
        assert!(!out.stdout.contains("[y/N]"));
        assert_eq!(fakes.ssh.0.lock().unwrap().len(), 1);
    }

    #[test]
    fn poweroff_unknown_host_errors_before_prompt() {
        let fakes = Fakes::default();
        let err = run(&fakes, &["poweroff", "ghost"], "y\n").err().unwrap();
        assert!(err.to_string().contains("ghost"));
        assert!(fakes.ssh.0.lock().unwrap().is_empty());
    }

    #[test]
    fn completions_need_no_config() {
        let path = unique_tmp("completions").join("okiro.toml");
        let out = run_at(&Fakes::default(), &path, &["completions", "bash"], "").unwrap();
        assert!(out.stdout.contains("_okiro()"), "{}", out.stdout);
    }
}
