<p align="center">
  <img src="docs/images/readme/hero.svg" width="100%" alt="okiro (起きろ): wake, check, reach and shut down your computers from the terminal. The command okiro wake laptop sends a magic packet.">
</p>

<p align="center">
  <a href="https://crates.io/crates/okiro"><img src="https://img.shields.io/crates/v/okiro.svg" alt="okiro on crates.io"></a>
  <a href="https://github.com/eRgo35/okiro/actions/workflows/ci.yml"><img src="https://github.com/eRgo35/okiro/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT-FF8A5B" alt="MIT license"></a>
</p>

<p align="center">
  <a href="#installation"><b>Installation</b></a> ·
  <a href="#configuration">Configuration</a> ·
  <a href="#commands">Commands</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

<p align="center">
  <img src="docs/images/readme/status.svg" width="100%" alt="Output of okiro status: laptop is up with 0.1 ms latency, nas is down">
</p>

<p align="center"><sub>Output of <code>okiro status</code> with two example hosts.</sub></p>

# okiro (起きろ)

A small command-line tool for remote computer wakeup, management, and shutdown.

起きろ (Japanese for "wake up") provides simple commands to wake machines via Wake-on-LAN, check reachability, open remote web interfaces, SSH into hosts, and perform remote shutdowns — all driven from a small, configurable command-line client.

## How it works

<p align="center">
  <img src="docs/images/readme/how-it-works.svg" width="100%" alt="okiro reads your computers from okiro.toml. wake sends a magic packet, ping and status use ping, ssh and poweroff use SSH, and browse opens the web interface in your browser.">
</p>

## Installation

From crates.io:

```bash
cargo install okiro
```

Prebuilt binaries and shell/PowerShell installers are attached to each
[GitHub release](https://github.com/eRgo35/okiro/releases).

From source (Rust 1.88+):

```bash
cargo install --path crates/okiro
```

## Configuration

Default config path is resolved via the `dirs` crate:

| Platform | Path                                                              |
|----------|-------------------------------------------------------------------|
| Linux    | `$XDG_CONFIG_HOME/okiro/okiro.toml` (default `~/.config/okiro/okiro.toml`) |
| macOS    | `~/Library/Application Support/okiro/okiro.toml`                  |
| Windows  | `%APPDATA%\okiro\okiro.toml`                                      |

Override the location with `--config <PATH>`, or with the `OKIRO_CONFIG`
environment variable. The flag wins over the variable.

Example `okiro.toml`:

```toml
[[hosts]]
name = "laptop"
mac  = "aa:bb:cc:dd:ee:ff"
host = "laptop.example.local"
ssh_user = "mike"
ssh_port = 22
url = "https://laptop.example.local:8080"
poweroff_cmd = "sudo shutdown -h now"
```

Only `name` and `mac` are required.

| Field          | Used by                         | Default                    |
|----------------|---------------------------------|----------------------------|
| `name`         | everything                      | required                   |
| `mac`          | `wake`                          | required                   |
| `host`         | `ping`, `status`, `ssh`, `browse`, `poweroff` | `name`       |
| `url`          | `browse`                        | `http://{host}`            |
| `ssh_user`     | `ssh`, `poweroff`               | your ssh default           |
| `ssh_port`     | `ssh`, `poweroff`               | your ssh default (22)      |
| `poweroff_cmd` | `poweroff`                      | `sudo shutdown -h now`     |

`wake` broadcasts the magic packet to `255.255.255.255:9`, so the target
must be on the same LAN segment as the machine running okiro.

## Commands

```txt
$ okiro --help
Usage: okiro [OPTIONS] <COMMAND>

Commands:
  wake         Send Wake-on-LAN to a configured host
  ping         Ping a configured host once (exit code 1 if it is down)
  status       Ping all configured hosts and show a status table
  poweroff     Shut a host down over SSH (runs its `poweroff_cmd`)
  browse       Open a host's web interface in the default browser
  ssh          Open an SSH session to a host, or run a command on it
  list         List configured hosts
  completions  Print a shell completion script to stdout

Options:
      --config <PATH>  Config file (overrides `OKIRO_CONFIG` and the default location)
      --json           Print JSON (affects `list`, `ping` and `status`)
```

Examples:

```sh
okiro wake laptop
okiro status                  # table of every host, pinged in parallel
okiro ping laptop --timeout 5
okiro ssh laptop -- uptime
okiro poweroff laptop         # asks for confirmation; -y to skip
okiro --json list
okiro completions zsh > ~/.zfunc/_okiro
```

`ping` and `status` call the system `ping` binary, so no root is needed.
`ssh` and `poweroff` call the system `ssh` binary, so your
`~/.ssh/config` and agent apply.

## Project layout

This is a Cargo workspace:

- `crates/okiro-core/` — library: config parsing, host resolution,
  trait-based I/O (`WolSender`, `Pinger`, `SshRunner`,
  `BrowserOpener`).
- `crates/okiro/` — binary: clap CLI, calls into `okiro-core`.

## Releasing

1. Bump `version` (and the `=x.y.z` pin on `okiro-core`) in the root
   `Cargo.toml`, run `cargo update -w`, and add a CHANGELOG entry.
2. Tag and push: `git tag v1.2.3 && git push origin v1.2.3`.

The tag triggers `release.yml` (cargo-dist builds the binaries and
installers into a GitHub release) and `publish-crates.yml` (publishes
`okiro-core`, then `okiro`, to crates.io using the
`CARGO_REGISTRY_TOKEN` secret). Tags with a prerelease suffix are not
published to crates.io.

## License

MIT. See [`LICENSE-MIT`](LICENSE-MIT).