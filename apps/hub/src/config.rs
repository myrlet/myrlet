//! Hub configuration: `MYRLET_HOME` and the optional `hub/hub.yaml`.
//!
//! Only `bindAddr`, `uiEnabled`, `shutdownTimeoutMs`, optional `archiveRetentionDays`,
//! the static `webhooks` list, and the opt-in `mcp` block are configurable from `hub/hub.yaml`;
//! every other bound is a fixed constant from `storage.md#fixed-constants`. Environment
//! variables never override the file. `archiveRetentionDays`, `mcp.mode`,
//! `mcp.allowAdminToken`, and `mcp.oauth.allowedSubjects`/`allowedEmails` may be overridden at
//! runtime through Admin settings without restarting; the startup values remain their defaults.

use std::net::SocketAddr;
use std::path::Path;

use protocol::{verify_private_file, MyrletHome, RuntimeSettingsDefaults};
use serde::Deserialize;

use crate::error::ConfigError;
use crate::mcp::config::{self as mcp_config, McpConfig};
use crate::webhooks::{self, RawWebhook, Webhook};

const BIND_ADDR: &str = "127.0.0.1:4140";
pub(crate) const MAX_BODY_BYTES: usize = protocol::MAX_REQUEST_BODY_BYTES;
pub(crate) const MAX_BUNDLE_BYTES: usize = 1024 * 1024;
pub(crate) const REQUEST_TIMEOUT_MS: u64 = 30_000;
pub(crate) const MAX_CONCURRENT_REQUESTS: usize = 128;
/// Hub-wide detached Worker relays waiting for a control reply or durable record.
pub(crate) const MAX_CONCURRENT_RELAYS: usize = MAX_CONCURRENT_REQUESTS;
/// Hub-wide explicit outbound webhook connectivity tests.
pub(crate) const MAX_CONCURRENT_WEBHOOK_TESTS: usize = 4;
/// Hub-wide `/v1/events` and `GET /mcp` SSE streams.
pub(crate) const MAX_CONCURRENT_LIVE_STREAMS: usize = 128;
/// Hub-wide admitted Worker WSS sessions, acquired after auth and before upgrade.
pub(crate) const MAX_CONCURRENT_WSS_CONNECTIONS: usize = 128;
/// Hub-wide long-poll `myrlet_watch_attention` calls.
pub(crate) const MAX_CONCURRENT_MCP_WATCHES: usize = 32;
/// Hub-wide Remote MCP Events callback DNS/HTTPS verifications.
pub(crate) const MAX_CONCURRENT_EVENT_VERIFICATIONS: usize = 8;
/// Concurrent costed Web-login verifications. Each attempt performs one fixed-cost PBKDF2
/// derivation, so this bounds the CPU a burst of login attempts can occupy.
pub(crate) const MAX_CONCURRENT_WEB_LOGINS: usize = 4;
const SHUTDOWN_TIMEOUT_MS: u64 = 30_000;
/// Redeemed or expired pairing codes are kept this long for debugging, then pruned.
pub(crate) const PAIRING_CODE_RETENTION_MS: i64 = 24 * 60 * 60 * 1_000;
/// `Idempotency-Key` rows are kept this long; no caller replays one this old.
pub(crate) const IDEMPOTENCY_RETENTION_MS: i64 = store::idempotency::RETENTION_MS;
/// Abandoned, unconfirmed Artifact uploads are swept after this age; confirmed Artifacts
/// never expire.
pub(crate) const ARTIFACT_UPLOAD_RETENTION_MS: i64 = protocol::ARTIFACT_UPLOAD_RETENTION_MS;
pub(crate) const SNAPSHOT_MAX_TASKS: usize = 500;
pub(crate) const HEARTBEAT_INTERVAL_MS: u64 = 5_000;

/// The Hub requires no Admin environment variable: Admin credentials live in SQLite and
/// Local Root is an operating-system capability.
#[derive(Clone, Debug)]
pub struct HubConfig {
    pub bind_addr: SocketAddr,
    pub home: MyrletHome,
    pub shutdown_timeout_ms: u64,
    pub ui_enabled: bool,
    /// Optional archive file retention in days; `None` keeps confirmed archives forever.
    pub archive_retention_days: Option<u64>,
    /// Validated static outbound webhooks; empty disables all webhook delivery.
    pub webhooks: Vec<Webhook>,
    /// Opt-in Hub-native Remote MCP and its safety/OAuth settings.
    pub mcp: McpConfig,
}

/// The keys `hub/hub.yaml` accepts; any other key is rejected.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FileConfig {
    bind_addr: Option<String>,
    shutdown_timeout_ms: Option<u64>,
    ui_enabled: Option<bool>,
    archive_retention_days: Option<u64>,
    #[serde(default)]
    webhooks: Vec<RawWebhook>,
    mcp: Option<mcp_config::RawMcpConfig>,
}

impl HubConfig {
    /// Startup defaults for runtime-overridable settings, resolved from `hub.yaml` and the
    /// built-in defaults.
    pub fn runtime_defaults(&self) -> RuntimeSettingsDefaults {
        let mut defaults = self.mcp.runtime_defaults();
        defaults.archive_retention_days = self.archive_retention_days;
        defaults
    }

    /// Resolve the optional private `hub/hub.yaml` against the default data root.
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::load(None)
    }

    /// Resolve against an explicit data root, for tests. The file is the only override:
    /// no environment variable can change these values.
    pub fn load(root: Option<&Path>) -> Result<Self, ConfigError> {
        let home = MyrletHome::resolve(root)?;
        let file = read_file_config(&home)?;
        let bind_addr = parse_addr(file.bind_addr.as_deref().unwrap_or(BIND_ADDR))?;
        if file.archive_retention_days == Some(0) {
            return Err(ConfigError::InvalidArchiveRetentionDays);
        }
        let webhooks =
            webhooks::config::validate(file.webhooks).map_err(ConfigError::InvalidWebhook)?;
        let mcp = mcp_config::parse(file.mcp)?;
        Ok(Self {
            bind_addr,
            home,
            shutdown_timeout_ms: file.shutdown_timeout_ms.unwrap_or(SHUTDOWN_TIMEOUT_MS),
            ui_enabled: file.ui_enabled.unwrap_or(true),
            archive_retention_days: file.archive_retention_days,
            webhooks,
            mcp,
        })
    }
}

fn parse_addr(raw: &str) -> Result<SocketAddr, ConfigError> {
    raw.parse()
        .map_err(|_| ConfigError::InvalidBindAddr(raw.to_string()))
}

fn read_file_config(home: &MyrletHome) -> Result<FileConfig, ConfigError> {
    let path = home.hub_config();
    verify_private_file(&path)?;
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_saphyr::from_str(&text).map_err(|error| ConfigError::Yaml {
            path,
            // Display and Debug may include YAML source snippets and rejected scalars.
            message: error.location().map_or_else(
                || "invalid configuration".to_owned(),
                |loc| format!("line {}, column {}", loc.line(), loc.column()),
            ),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(FileConfig::default()),
        Err(source) => Err(ConfigError::Io(source)),
    }
}

#[cfg(test)]
mod tests {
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

    fn load(root: &Path) -> Result<HubConfig, ConfigError> {
        HubConfig::load(Some(root))
    }

    /// A file that carries the accepted keys resolves every override.
    #[test]
    fn accepts_the_accepted_keys() {
        let home = write_home(
            "bindAddr: 127.0.0.1:5150\nuiEnabled: false\nshutdownTimeoutMs: 4500\narchiveRetentionDays: 30\n",
        );
        let config = load(home.path()).unwrap();
        assert_eq!(config.bind_addr, "127.0.0.1:5150".parse().unwrap());
        assert!(!config.ui_enabled);
        assert_eq!(config.shutdown_timeout_ms, 4_500);
        assert_eq!(config.archive_retention_days, Some(30));
    }

    #[test]
    fn rejects_an_invalid_bind_address_instead_of_using_the_default() {
        let home = write_home("bindAddr: localhost:4140\n");
        assert!(matches!(
            load(home.path()),
            Err(ConfigError::InvalidBindAddr(raw)) if raw == "localhost:4140"
        ));
    }

    #[test]
    fn rejects_zero_archive_retention_days() {
        let home = write_home("archiveRetentionDays: 0\n");
        assert!(matches!(
            load(home.path()),
            Err(ConfigError::InvalidArchiveRetentionDays)
        ));
    }

    /// Any key outside the accepted set is a startup error, not silently ignored.
    #[test]
    fn rejects_unknown_keys() {
        let home = write_home("bindAddr: 127.0.0.1:5150\nmaxBodyBytes: 1024\n");
        assert!(matches!(load(home.path()), Err(ConfigError::Yaml { .. })));
    }

    /// An earlier knob name must fail: bounds are fixed constants, not file settings.
    #[test]
    fn rejects_fixed_bounds_as_keys() {
        let home = write_home("heartbeatIntervalMs: 1000\n");
        assert!(matches!(load(home.path()), Err(ConfigError::Yaml { .. })));
    }

    /// The file is the only override: there is no environment knob that can change it.
    #[test]
    fn the_file_is_the_only_override() {
        let home =
            write_home("bindAddr: 127.0.0.1:5150\nuiEnabled: true\nshutdownTimeoutMs: 4500\n");
        let config = load(home.path()).unwrap();
        assert_eq!(config.bind_addr, "127.0.0.1:5150".parse().unwrap());
        assert!(config.ui_enabled);
        assert_eq!(config.shutdown_timeout_ms, 4_500);
    }

    /// With no file, the documented defaults apply, and no Admin environment variable is
    /// required.
    #[test]
    fn defaults_without_a_file_or_admin_token() {
        let home = tempfile::tempdir().unwrap();
        let config = load(home.path()).unwrap();
        assert_eq!(config.bind_addr, BIND_ADDR.parse().unwrap());
        assert!(config.ui_enabled);
        assert_eq!(config.shutdown_timeout_ms, SHUTDOWN_TIMEOUT_MS);
        assert!(!config.mcp.enabled);
        assert_eq!(config.mcp.mode, protocol::McpMode::ReadOnly);
        assert!(!config.mcp.allow_admin_token);
        assert!(config.mcp.oauth.is_none());
    }

    #[test]
    fn accepts_the_mcp_block_and_oauth_settings() {
        let home = write_home(
            "mcp:\n  enabled: true\n  mode: light_actions\n  allowAdminToken: true\n  oauth:\n    issuer: https://id.example.test\n    publicResourceUrl: https://hub.example.test\n    audience: myrlet-mcp\n    jwksUrl: https://id.example.test/jwks.json\n    allowedSubjects: [alice]\n    allowedEmails: [bob@example.test]\n",
        );
        let config = load(home.path()).unwrap();
        assert!(config.mcp.enabled);
        assert_eq!(config.mcp.mode, protocol::McpMode::LightActions);
        assert!(config.mcp.allow_admin_token);
        let oauth = config.mcp.oauth.unwrap();
        assert_eq!(oauth.issuer, "https://id.example.test");
        assert_eq!(
            oauth.metadata_url(),
            "https://hub.example.test/.well-known/oauth-protected-resource"
        );
        assert_eq!(oauth.audience.as_deref(), Some("myrlet-mcp"));
        assert_eq!(oauth.allowed_subjects, vec!["alice".to_owned()]);
        assert_eq!(oauth.allowed_emails, vec!["bob@example.test".to_owned()]);
    }

    #[test]
    fn rejects_invalid_mcp_mode_keys_and_urls() {
        for contents in [
            "mcp:\n  mode: admin\n",
            "mcp:\n  unknownKey: true\n",
            "mcp:\n  oauth:\n    issuer: not-a-url\n    publicResourceUrl: https://hub.example.test\n",
            "mcp:\n  oauth:\n    issuer: https://id.example.test\n    publicResourceUrl: ftp://hub.example.test\n",
            "mcp:\n  oauth:\n    issuer: https://id.example.test\n    publicResourceUrl: https://hub.example.test\n    allowedSubjects: ['']\n",
        ] {
            let home = write_home(contents);
            assert!(
                matches!(load(home.path()), Err(ConfigError::InvalidMcp(_) | ConfigError::Yaml { .. })),
                "expected rejection for {contents:?}"
            );
        }
    }
}
