//! Hub configuration: `MYRLET_HOME`, the optional `hub/hub.yaml`, and env overrides.
//!
//! Only `bindAddr`, `uiEnabled`, and `shutdownTimeoutMs` are configurable; every other
//! bound is a fixed constant from `configuration.md#fixed-constants`.

use std::net::SocketAddr;
use std::path::Path;

use myrlet_protocol::{verify_private_file, MyrletHome};
use serde::Deserialize;

use crate::error::ConfigError;

const BIND_ADDR: &str = "127.0.0.1:4140";
pub(crate) const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
pub(crate) const MAX_BUNDLE_BYTES: usize = 1024 * 1024;
pub(crate) const REQUEST_TIMEOUT_MS: u64 = 30_000;
pub(crate) const MAX_CONCURRENT_REQUESTS: usize = 128;
const SHUTDOWN_TIMEOUT_MS: u64 = 30_000;
pub(crate) const EVENT_RETENTION_WINDOW: usize = 10_000;
pub(crate) const SNAPSHOT_MAX_TASKS: usize = 500;
pub(crate) const HEARTBEAT_INTERVAL_MS: u64 = 5_000;
pub(crate) const LEASE_TTL_MS: u64 = 15_000;

const ENV_ADMIN_TOKEN: &str = "MYRLET_ADMIN_TOKEN";
const ENV_BIND: &str = "MYRLET_HUB_BIND";
const ENV_SHUTDOWN_TIMEOUT_MS: &str = "MYRLET_HUB_SHUTDOWN_TIMEOUT_MS";
const ENV_UI: &str = "MYRLET_HUB_UI";

#[derive(Clone)]
pub struct HubConfig {
    pub bind_addr: SocketAddr,
    pub admin_token: String,
    pub home: MyrletHome,
    pub shutdown_timeout_ms: u64,
    pub ui_enabled: bool,
}

impl std::fmt::Debug for HubConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HubConfig")
            .field("bind_addr", &self.bind_addr)
            .field("admin_token", &"<redacted>")
            .field("home", &self.home)
            .field("shutdown_timeout_ms", &self.shutdown_timeout_ms)
            .field("ui_enabled", &self.ui_enabled)
            .finish_non_exhaustive()
    }
}

/// The three keys `hub/hub.yaml` accepts; any other key is rejected.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FileConfig {
    bind_addr: Option<String>,
    shutdown_timeout_ms: Option<u64>,
    ui_enabled: Option<bool>,
}

impl HubConfig {
    /// Resolve the environment and the optional private `hub/hub.yaml` (env wins).
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::load(None, env_var)
    }

    /// Resolve against an explicit data root and environment lookup, for tests.
    pub fn load(
        root: Option<&Path>,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, ConfigError> {
        let home = MyrletHome::resolve(root)?;
        let file = read_file_config(&home)?;
        let bind_addr = match env(ENV_BIND).or(file.bind_addr) {
            Some(raw) => parse_addr(&raw)?,
            None => parse_addr(BIND_ADDR)?,
        };
        let shutdown_timeout_ms = match env(ENV_SHUTDOWN_TIMEOUT_MS) {
            Some(raw) => parse_u64(ENV_SHUTDOWN_TIMEOUT_MS, &raw)?,
            None => file.shutdown_timeout_ms.unwrap_or(SHUTDOWN_TIMEOUT_MS),
        };
        let ui_enabled = match env(ENV_UI) {
            Some(raw) => parse_bool(ENV_UI, &raw)?,
            None => file.ui_enabled.unwrap_or(true),
        };
        Ok(Self {
            bind_addr,
            admin_token: env(ENV_ADMIN_TOKEN).ok_or(ConfigError::MissingAdminToken)?,
            home,
            shutdown_timeout_ms,
            ui_enabled,
        })
    }
}

fn parse_addr(raw: &str) -> Result<SocketAddr, ConfigError> {
    raw.parse()
        .map_err(|_| ConfigError::InvalidBindAddr(raw.to_string()))
}

fn parse_u64(name: &str, raw: &str) -> Result<u64, ConfigError> {
    raw.parse().map_err(|_| ConfigError::InvalidNumber {
        name: name.to_string(),
        value: raw.to_string(),
    })
}

fn parse_bool(name: &str, raw: &str) -> Result<bool, ConfigError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        _ => Err(ConfigError::InvalidBool {
            name: name.to_string(),
            value: raw.to_string(),
        }),
    }
}

fn read_file_config(home: &MyrletHome) -> Result<FileConfig, ConfigError> {
    let path = home.hub_config();
    verify_private_file(&path)?;
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_saphyr::from_str(&text).map_err(|error| ConfigError::Yaml {
            path,
            message: error.to_string(),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(FileConfig::default()),
        Err(source) => Err(ConfigError::Io(source)),
    }
}

fn env_var(name: &str) -> Option<String> {
    match std::env::var_os(name) {
        Some(value) if !value.is_empty() => Some(value.to_string_lossy().into_owned()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::Path;

    use super::*;

    fn write_home(contents: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let hub_dir = dir.path().join("hub");
        std::fs::create_dir(&hub_dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hub_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let path = hub_dir.join("hub.yaml");
        std::fs::write(&path, contents).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        dir
    }

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect()
    }

    fn load(root: &Path, pairs: &[(&str, &str)]) -> Result<HubConfig, ConfigError> {
        let env = env(pairs);
        HubConfig::load(Some(root), |name| env.get(name).cloned())
    }

    /// A file that carries exactly the three accepted keys resolves every override.
    #[test]
    fn accepts_the_three_keys() {
        let home =
            write_home("bindAddr: 127.0.0.1:5150\nuiEnabled: false\nshutdownTimeoutMs: 4500\n");
        let config = load(home.path(), &[("MYRLET_ADMIN_TOKEN", "token")]).unwrap();
        assert_eq!(config.bind_addr, "127.0.0.1:5150".parse().unwrap());
        assert!(!config.ui_enabled);
        assert_eq!(config.shutdown_timeout_ms, 4_500);
    }

    /// Any key outside the three is a startup error, not silently ignored.
    #[test]
    fn rejects_unknown_keys() {
        let home = write_home("bindAddr: 127.0.0.1:5150\nmaxBodyBytes: 1024\n");
        assert!(matches!(
            load(home.path(), &[("MYRLET_ADMIN_TOKEN", "token")]),
            Err(ConfigError::Yaml { .. })
        ));
    }

    /// An earlier knob name must fail: bounds are fixed constants, not file settings.
    #[test]
    fn rejects_fixed_bounds_as_keys() {
        let home = write_home("heartbeatIntervalMs: 1000\n");
        assert!(matches!(
            load(home.path(), &[("MYRLET_ADMIN_TOKEN", "token")]),
            Err(ConfigError::Yaml { .. })
        ));
    }

    /// Environment variables win over the file for every overridable default.
    #[test]
    fn env_wins_over_file() {
        let home =
            write_home("bindAddr: 127.0.0.1:5150\nuiEnabled: true\nshutdownTimeoutMs: 4500\n");
        let config = load(
            home.path(),
            &[
                ("MYRLET_ADMIN_TOKEN", "token"),
                ("MYRLET_HUB_BIND", "127.0.0.1:6160"),
                ("MYRLET_HUB_UI", "false"),
                ("MYRLET_HUB_SHUTDOWN_TIMEOUT_MS", "9000"),
            ],
        )
        .unwrap();
        assert_eq!(config.bind_addr, "127.0.0.1:6160".parse().unwrap());
        assert!(!config.ui_enabled);
        assert_eq!(config.shutdown_timeout_ms, 9_000);
    }

    /// With no file, the documented defaults apply.
    #[test]
    fn defaults_without_a_file() {
        let home = tempfile::tempdir().unwrap();
        let config = load(home.path(), &[("MYRLET_ADMIN_TOKEN", "token")]).unwrap();
        assert_eq!(config.bind_addr, BIND_ADDR.parse().unwrap());
        assert!(config.ui_enabled);
        assert_eq!(config.shutdown_timeout_ms, SHUTDOWN_TIMEOUT_MS);
    }

    /// A missing Admin token still fails closed whatever the file says.
    #[test]
    fn requires_admin_token() {
        let home = tempfile::tempdir().unwrap();
        assert!(matches!(
            load(home.path(), &[]),
            Err(ConfigError::MissingAdminToken)
        ));
    }
}
