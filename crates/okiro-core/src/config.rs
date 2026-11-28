//! Configuration loader.
//!
//! The shape of `okiro.toml` is intentionally minimal: a top-level
//! array of `[[hosts]]` tables, each with a required `name` and `mac`
//! plus optional `host`, `url`, `ssh_user`, `ssh_port`, and
//! `poweroff_cmd`. [`default_path`] gives the platform default
//! location.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::error::{ConfigError, CoreError};
use crate::host::{Host, HostError, MacAddr};
use std::str::FromStr;

/// Validated, in-memory configuration.
#[derive(Debug, Default, Clone)]
pub struct Config {
    hosts: Vec<Host>,
}

/// Wire format of `okiro.toml` (private — callers go through
/// [`Config::from_toml_str`] / [`Config::load`]).
#[derive(Debug, Default, Deserialize)]
struct RawConfigFile {
    #[serde(default)]
    hosts: Vec<RawHost>,
}

#[derive(Debug, Deserialize)]
struct RawHost {
    name: String,
    mac: String,
    #[serde(default)]
    host: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    ssh_user: Option<String>,
    #[serde(default)]
    ssh_port: Option<u16>,
    #[serde(default)]
    poweroff_cmd: Option<String>,
}

impl Config {
    /// Load and validate a config from a TOML string.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Parse`] if the TOML is malformed, or
    /// [`ConfigError::DuplicateHost`] / [`ConfigError::InvalidMac`]
    /// if the entries are inconsistent.
    pub fn from_toml_str(s: &str) -> Result<Self, CoreError> {
        let raw: RawConfigFile = toml::from_str(s).map_err(|source| {
            CoreError::Config(ConfigError::Parse {
                path: "<inline>".to_owned(),
                source,
            })
        })?;
        Self::from_raw(raw)
    }

    /// Load and validate a config from an arbitrary file path.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::NotFound`] if the file does not exist,
    /// [`ConfigError::Read`] if it cannot be read, or any error from
    /// [`Self::from_toml_str`].
    pub fn load(path: impl AsRef<Path>) -> Result<Self, CoreError> {
        let path = path.as_ref();
        let s = fs::read_to_string(path).map_err(|source| {
            let path = path.display().to_string();
            CoreError::Config(if source.kind() == std::io::ErrorKind::NotFound {
                ConfigError::NotFound { path }
            } else {
                ConfigError::Read { path, source }
            })
        })?;
        Self::from_toml_str(&s).map_err(|err| match err {
            CoreError::Config(ConfigError::Parse { source, .. }) => {
                CoreError::Config(ConfigError::Parse {
                    path: path.display().to_string(),
                    source,
                })
            }
            other => other,
        })
    }

    fn from_raw(raw: RawConfigFile) -> Result<Self, CoreError> {
        let mut hosts = Vec::with_capacity(raw.hosts.len());
        let mut seen: HashMap<String, ()> = HashMap::with_capacity(raw.hosts.len());

        for raw_host in raw.hosts {
            if seen.insert(raw_host.name.clone(), ()).is_some() {
                return Err(CoreError::Config(ConfigError::DuplicateHost {
                    name: raw_host.name,
                }));
            }
            let mac = MacAddr::from_str(&raw_host.mac).map_err(|source| {
                CoreError::Config(ConfigError::InvalidMac {
                    name: raw_host.name.clone(),
                    mac: raw_host.mac.clone(),
                    source,
                })
            })?;
            hosts.push(Host {
                name: raw_host.name,
                mac,
                host: raw_host.host,
                url: raw_host.url,
                ssh_user: raw_host.ssh_user,
                ssh_port: raw_host.ssh_port,
                poweroff_cmd: raw_host.poweroff_cmd,
            });
        }

        Ok(Self { hosts })
    }

    /// All configured hosts in load order.
    #[must_use]
    pub fn hosts(&self) -> &[Host] {
        &self.hosts
    }

    /// Look up a host by name.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::Host`] (variant [`HostError::NotFound`])
    /// if no entry matches.
    pub fn resolve(&self, name: &str) -> Result<&Host, CoreError> {
        self.hosts.iter().find(|h| h.name == name).ok_or_else(|| {
            CoreError::Host(HostError::NotFound {
                name: name.to_owned(),
            })
        })
    }
}

/// Cross-platform default config path.
///
/// Resolution order (first match wins):
///   * Linux: `XDG_CONFIG_HOME/okiro/okiro.toml`, falling back to
///     `~/.config/okiro/okiro.toml`.
///   * macOS: `~/Library/Application Support/okiro/okiro.toml` via
///     `dirs::config_dir`.
///   * Windows: `%APPDATA%\okiro\okiro.toml` via `dirs::config_dir`.
///
/// Returns `None` if the platform cannot determine a config directory
/// (extremely rare; e.g. no `$HOME` and no XDG override on Linux).
#[must_use]
pub fn default_path() -> Option<PathBuf> {
    let dir = dirs::config_dir()?;
    Some(dir.join("okiro").join("okiro.toml"))
}

#[cfg(test)]
#[allow(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal_config() {
        let toml = r#"
                [[hosts]]
                name = "laptop"
                mac  = "aa:bb:cc:dd:ee:ff"
            "#;
        let cfg = Config::from_toml_str(toml).expect("valid minimal config");
        assert_eq!(cfg.hosts().len(), 1);
        let h = cfg.resolve("laptop").expect("laptop present");
        assert_eq!(h.mac.to_string(), "AA:BB:CC:DD:EE:FF");
        assert!(h.ssh_port.is_none());
    }

    #[test]
    fn rejects_duplicate_host_names() {
        let toml = r#"
                [[hosts]]
                name = "laptop"
                mac  = "aa:bb:cc:dd:ee:ff"
                [[hosts]]
                name = "laptop"
                mac  = "11:22:33:44:55:66"
            "#;
        let err = Config::from_toml_str(toml).expect_err("duplicates");
        assert!(matches!(
            err,
            CoreError::Config(ConfigError::DuplicateHost { .. })
        ));
    }

    #[test]
    fn rejects_invalid_mac() {
        let toml = r#"
                [[hosts]]
                name = "laptop"
                mac  = "not-a-mac"
            "#;
        let err = Config::from_toml_str(toml).expect_err("bad mac");
        assert!(matches!(
            err,
            CoreError::Config(ConfigError::InvalidMac { .. })
        ));
    }

    #[test]
    fn resolve_returns_not_found() {
        let cfg = Config::from_toml_str(
            r#"
                [[hosts]]
                name = "laptop"
                mac  = "aa:bb:cc:dd:ee:ff"
            "#,
        )
        .unwrap();
        let err = cfg.resolve("desktop").expect_err("missing host");
        assert!(matches!(err, CoreError::Host(HostError::NotFound { .. })));
    }

    #[test]
    fn parses_url_and_optional_fields() {
        let cfg = Config::from_toml_str(
            r#"
                [[hosts]]
                name = "media01"
                mac  = "aa:bb:cc:dd:ee:ff"
                host = "10.0.0.5"
                url  = "https://media01.lan:8443"
                ssh_user = "mike"
                ssh_port = 2222
                poweroff_cmd = "systemctl poweroff"
            "#,
        )
        .unwrap();
        let h = cfg.resolve("media01").unwrap();
        assert_eq!(h.url.as_deref(), Some("https://media01.lan:8443"));
        assert_eq!(h.host.as_deref(), Some("10.0.0.5"));
        assert_eq!(h.ssh_user.as_deref(), Some("mike"));
        assert_eq!(h.ssh_port, Some(2222));
        assert_eq!(h.poweroff_cmd.as_deref(), Some("systemctl poweroff"));
    }

    #[test]
    fn url_is_optional() {
        let cfg = Config::from_toml_str(
            r#"
                [[hosts]]
                name = "laptop"
                mac  = "aa:bb:cc:dd:ee:ff"
            "#,
        )
        .unwrap();
        assert!(cfg.resolve("laptop").unwrap().url.is_none());
    }

    #[test]
    fn missing_file_names_path() {
        let path = std::env::temp_dir().join("okiro-definitely-missing-dir/okiro.toml");
        let err = Config::load(&path).expect_err("missing file");
        assert!(matches!(
            err,
            CoreError::Config(ConfigError::NotFound { .. })
        ));
        let msg = err.to_string();
        assert!(msg.contains(&path.display().to_string()), "{msg}");
        assert!(msg.contains("create it there"), "{msg}");
    }

    #[test]
    fn default_path_is_under_config_dir() {
        let p = default_path().expect("a config dir exists on this host");
        assert!(p.ends_with("okiro/okiro.toml"), "got {p:?}");
    }
}
