//! Hub-local Root control channel over `$MYRLET_HOME/hub/admin.sock`.
//!
//! This is an operating-system capability, not a bearer credential: the Hub accepts one
//! request per connection only from the OS administrator identity it verified through
//! peer credentials, and the CLI selects this path only through a command with `--local`.
//! It is never translated into HTTP and it ignores `MYRLET_HUB_URL` / `MYRLET_ADMIN_TOKEN`.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::admin::{AdminCredentialSummary, ApiCredentialTier, IssueAdminCredentialResponse};

/// Bound on one local Root reply, matching the fixed command request bound.
pub const MAX_LOCAL_ADMIN_REPLY_BYTES: usize = 1024 * 1024;
/// Bound on one local Root request and reply.
pub const LOCAL_ADMIN_TIMEOUT: Duration = Duration::from_secs(30);

/// One Hub-local Root operation.
///
/// `Debug` is written by hand: the passphrase commands carry PBKDF2 verifier material that
/// must never reach a log line, and any future formatter of this type would otherwise
/// disclose it. Only the stable operation label and non-secret identifiers are shown.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "operation",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum LocalAdminCommand {
    /// Issue one new per-device CLI/API credential; the secret is returned once.
    CredentialIssue {
        #[serde(default)]
        tier: ApiCredentialTier,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    /// Revoke one Admin CLI credential.
    CredentialRevoke { credential_id: String },
    /// Revoke every remote Admin credential and clear the Web Admin Token.
    RevokeAll,
    /// Issued Admin CLI credentials.
    CredentialsList,
    /// Create the initial Web Admin Token; fails when one already exists.
    WebTokenCreate,
    /// Replace the Web Admin Token.
    WebTokenRotate,
    /// Create the initial operator-chosen Web login passphrase from its derived verifier.
    WebPasswordCreate { verifier: String },
    /// Replace the Web login credential with an operator-chosen passphrase verifier.
    WebPasswordRotate { verifier: String },
    /// Write a consistent tar.gz backup of the Hub data root to `output`.
    Backup { output: String },
    /// Prune old terminal archive files and expired idempotency keys, then reclaim SQLite space.
    Prune { older_than_ms: i64, dry_run: bool },
}

impl std::fmt::Debug for LocalAdminCommand {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LocalAdminCommand")
            .field("operation", &self.kind())
            .field("verifier", &self.has_verifier().then_some("<redacted>"))
            .finish_non_exhaustive()
    }
}

impl LocalAdminCommand {
    /// Stable operation label used in replies and `--json` output.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::CredentialIssue { .. } => "credential_issue",
            Self::CredentialRevoke { .. } => "credential_revoke",
            Self::RevokeAll => "revoke_all",
            Self::CredentialsList => "credentials_list",
            Self::WebTokenCreate => "web_token_create",
            Self::WebTokenRotate => "web_token_rotate",
            Self::WebPasswordCreate { .. } => "web_password_create",
            Self::WebPasswordRotate { .. } => "web_password_rotate",
            Self::Backup { .. } => "backup",
            Self::Prune { .. } => "prune",
        }
    }

    /// Whether this command carries derived passphrase verifier material.
    fn has_verifier(&self) -> bool {
        matches!(
            self,
            Self::WebPasswordCreate { .. } | Self::WebPasswordRotate { .. }
        )
    }
}

/// The compact receipt of one completed Hub-local Root backup.
///
/// The per-file SHA-256 and size list lives in the archive's `manifest.json`; this receipt
/// stays small enough for the bounded local reply line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupSummary {
    /// Destination `.tar.gz` path the Hub wrote.
    pub output: String,
    /// Number of archived files, excluding `manifest.json`.
    pub files: u32,
    /// Archive byte size.
    pub bytes: u64,
    /// Lowercase hex SHA-256 of the complete `.tar.gz` archive.
    pub sha256: String,
}

/// The compact receipt of one Hub-local Root prune operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PruneSummary {
    /// Whether the command only reported eligible work and changed nothing.
    pub dry_run: bool,
    /// Number of archive files removed (or that would be removed by a dry run).
    pub files: u32,
    /// Number of expired idempotency-key rows removed (or selected by a dry run).
    pub idempotency_keys: u64,
    /// Bytes reclaimed by archive removal and, on a real run, SQLite WAL/checkpoint and
    /// VACUUM. A dry run counts only bytes of eligible archive files.
    pub bytes_freed: u64,
}

/// One local Root reply. `ok` is `false` for a refused operation; the message is safe text.
///
/// `Debug` is written by hand so a one-time issued Web Admin Token can never be logged; the
/// operator sees it on the terminal exactly once, through the CLI renderer.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalAdminReply {
    pub operation: String,
    pub ok: bool,
    pub message: String,
    /// Whether a shared Web login credential is provisioned. `list credentials --local`
    /// carries this so the CLI can refuse an invalid password create/rotate before
    /// reading a passphrase.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub web_credential_exists: bool,
    #[serde(default)]
    pub credentials: Vec<AdminCredentialSummary>,
    /// A newly created or rotated Web Admin Token, present once and never persisted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_admin_token: Option<String>,
    /// A newly issued per-device Admin CLI credential, present once and never persisted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admin_credential: Option<IssueAdminCredentialResponse>,
    /// Receipt of one completed `backup` operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<BackupSummary>,
    /// Receipt of one completed `prune` operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prune: Option<PruneSummary>,
}

impl LocalAdminReply {
    /// A successful reply carrying no value lists.
    pub fn ok(command: &LocalAdminCommand, message: impl Into<String>) -> Self {
        Self {
            operation: command.kind().to_string(),
            ok: true,
            message: message.into(),
            web_credential_exists: false,
            credentials: Vec::new(),
            web_admin_token: None,
            admin_credential: None,
            backup: None,
            prune: None,
        }
    }

    /// A refused reply; the Hub sends only a fixed safe message.
    pub fn refused(command: &LocalAdminCommand, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            ..Self::ok(command, message)
        }
    }

    /// The display token a create/rotate returned, if this reply carries one.
    pub fn issued_token(&self) -> Option<&str> {
        self.web_admin_token.as_deref()
    }
}

impl std::fmt::Debug for LocalAdminReply {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LocalAdminReply")
            .field("operation", &self.operation)
            .field("ok", &self.ok)
            .field("message", &self.message)
            .field("web_credential_exists", &self.web_credential_exists)
            .field("credentials", &self.credentials.len())
            .field(
                "web_admin_token",
                &self.web_admin_token.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "admin_credential",
                &self.admin_credential.as_ref().map(|_| "<redacted>"),
            )
            .field("backup", &self.backup.is_some())
            .field("prune", &self.prune.is_some())
            .finish_non_exhaustive()
    }
}

/// Send one command to the Hub-local Root socket and read its reply.
pub fn send_local_admin(
    socket: &Path,
    command: &LocalAdminCommand,
) -> Result<LocalAdminReply, LocalAdminChannelError> {
    let mut stream =
        UnixStream::connect(socket).map_err(|source| LocalAdminChannelError::Connect {
            path: socket.to_path_buf(),
            source,
        })?;
    stream
        .set_read_timeout(Some(LOCAL_ADMIN_TIMEOUT))
        .and_then(|()| stream.set_write_timeout(Some(LOCAL_ADMIN_TIMEOUT)))
        .map_err(|source| LocalAdminChannelError::Io {
            path: socket.to_path_buf(),
            source,
        })?;
    let line = serde_json::to_string(command).map_err(LocalAdminChannelError::Encode)?;
    stream
        .write_all(format!("{line}\n").as_bytes())
        .map_err(|source| LocalAdminChannelError::Io {
            path: socket.to_path_buf(),
            source,
        })?;
    let mut reader = BufReader::new(stream).take(MAX_LOCAL_ADMIN_REPLY_BYTES as u64);
    let mut reply = String::new();
    // An unauthorized peer is dropped without a reply. Depending on timing the platform
    // reports that as a read error or as an immediate close; both are the same refusal.
    if let Err(source) = reader.read_line(&mut reply) {
        if matches!(
            source.kind(),
            std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::BrokenPipe
        ) {
            return Err(LocalAdminChannelError::PeerRejected {
                path: socket.to_path_buf(),
            });
        }
        return Err(LocalAdminChannelError::Io {
            path: socket.to_path_buf(),
            source,
        });
    }
    if reply.trim().is_empty() {
        return Err(LocalAdminChannelError::PeerRejected {
            path: socket.to_path_buf(),
        });
    }
    serde_json::from_str(reply.trim()).map_err(LocalAdminChannelError::Decode)
}

/// Parse one local Root request line.
pub fn parse_local_admin_request(line: &str) -> Result<LocalAdminCommand, LocalAdminChannelError> {
    serde_json::from_str(line.trim()).map_err(LocalAdminChannelError::Decode)
}

/// Serialize one local Root reply, rejecting the complete line when it exceeds the bound.
pub fn encode_local_admin_reply(
    reply: &LocalAdminReply,
) -> Result<Vec<u8>, LocalAdminChannelError> {
    let bytes = serde_json::to_vec(reply).map_err(LocalAdminChannelError::Encode)?;
    if bytes.len() > MAX_LOCAL_ADMIN_REPLY_BYTES {
        return Err(LocalAdminChannelError::ReplyTooLarge {
            size: bytes.len(),
            limit: MAX_LOCAL_ADMIN_REPLY_BYTES,
        });
    }
    Ok(bytes)
}

/// Local Root channel failures.
#[derive(Debug, thiserror::Error)]
pub enum LocalAdminChannelError {
    #[error("no Hub-local Admin socket at {path:?}: {source}")]
    Connect {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("Hub-local Admin channel I/O failed at {path:?}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("local Admin request could not be encoded")]
    Encode(#[source] serde_json::Error),
    #[error(
        "the Hub at {path:?} closed the local connection: Local Root accepts only the OS \
         administrator identity (run this as UID 0, for example with `sudo`)"
    )]
    PeerRejected { path: PathBuf },
    #[error("local Admin reply was not a valid reply")]
    Decode(#[source] serde_json::Error),
    #[error("local Admin reply is {size} bytes, exceeding the {limit}-byte limit")]
    ReplyTooLarge { size: usize, limit: usize },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_and_replies_use_canonical_camel_case() {
        assert_eq!(
            serde_json::to_value(LocalAdminCommand::CredentialRevoke {
                credential_id: "adm_1".into()
            })
            .unwrap(),
            serde_json::json!({
                "operation": "credential_revoke",
                "credentialId": "adm_1",
            })
        );
        let reply = LocalAdminReply {
            web_admin_token: Some("secret".into()),
            ..LocalAdminReply::ok(&LocalAdminCommand::WebTokenCreate, "created")
        };
        let value = serde_json::to_value(&reply).unwrap();
        assert_eq!(value["webAdminToken"], "secret");
        assert_eq!(value["operation"], "web_token_create");
        assert_eq!(value["ok"], true);
        let refused = LocalAdminReply::refused(&LocalAdminCommand::RevokeAll, "denied");
        assert!(!refused.ok);
        assert!(refused.issued_token().is_none());
    }

    #[test]
    fn backup_command_and_receipt_use_canonical_camel_case() {
        let command = LocalAdminCommand::Backup {
            output: "/var/lib/myrlet/hub-backup.tar.gz".into(),
        };
        assert_eq!(command.kind(), "backup");
        assert_eq!(
            serde_json::to_value(&command).unwrap(),
            serde_json::json!({
                "operation": "backup",
                "output": "/var/lib/myrlet/hub-backup.tar.gz",
            })
        );
        let reply = LocalAdminReply {
            backup: Some(BackupSummary {
                output: "/var/lib/myrlet/hub-backup.tar.gz".into(),
                files: 4,
                bytes: 2048,
                sha256: "abc123".into(),
            }),
            ..LocalAdminReply::ok(&command, "backup written")
        };
        let value = serde_json::to_value(&reply).unwrap();
        assert_eq!(value["operation"], "backup");
        assert_eq!(
            value["backup"]["output"],
            "/var/lib/myrlet/hub-backup.tar.gz"
        );
        assert_eq!(value["backup"]["files"], 4);
        assert_eq!(value["backup"]["bytes"], 2048);
        assert_eq!(value["backup"]["sha256"], "abc123");
    }

    #[test]
    fn prune_command_and_receipt_use_canonical_camel_case() {
        let command = LocalAdminCommand::Prune {
            older_than_ms: 2_592_000_000,
            dry_run: true,
        };
        assert_eq!(command.kind(), "prune");
        assert_eq!(
            serde_json::to_value(&command).unwrap(),
            serde_json::json!({
                "operation": "prune",
                "olderThanMs": 2_592_000_000_i64,
                "dryRun": true,
            })
        );
        let reply = LocalAdminReply {
            prune: Some(PruneSummary {
                dry_run: true,
                files: 2,
                idempotency_keys: 3,
                bytes_freed: 4096,
            }),
            ..LocalAdminReply::ok(&command, "dry run")
        };
        let value = serde_json::to_value(&reply).unwrap();
        assert_eq!(value["operation"], "prune");
        assert_eq!(value["prune"]["dryRun"], true);
        assert_eq!(value["prune"]["files"], 2);
        assert_eq!(value["prune"]["idempotencyKeys"], 3);
        assert_eq!(value["prune"]["bytesFreed"], 4096);
    }

    #[test]
    fn a_request_round_trips_through_the_local_line() {
        let command = LocalAdminCommand::CredentialRevoke {
            credential_id: "adm_1".into(),
        };
        let line = serde_json::to_string(&command).unwrap();
        assert_eq!(parse_local_admin_request(&line).unwrap(), command);
        assert!(parse_local_admin_request(r#"{"operation":"unknown"}"#).is_err());
    }

    #[test]
    fn passphrase_commands_carry_only_the_derived_verifier() {
        let command = LocalAdminCommand::WebPasswordRotate {
            verifier: "pbkdf2-sha256$600000$aa$bb".into(),
        };
        let value = serde_json::to_value(&command).unwrap();
        assert_eq!(value["operation"], "web_password_rotate");
        assert_eq!(value["verifier"], "pbkdf2-sha256$600000$aa$bb");
        assert_eq!(command.kind(), "web_password_rotate");
    }

    /// The derived verifier is wire material only: neither its command nor an issued-token
    /// reply may disclose it through `Debug`, which is what a `tracing` field renders.
    #[test]
    fn debug_output_never_discloses_verifier_or_issued_token() {
        for command in [
            LocalAdminCommand::WebPasswordCreate {
                verifier: "pbkdf2-sha256$600000$aa$bb".into(),
            },
            LocalAdminCommand::WebPasswordRotate {
                verifier: "pbkdf2-sha256$600000$aa$bb".into(),
            },
        ] {
            let rendered = format!("{command:?}");
            assert!(
                !rendered.contains("pbkdf2-sha256$600000$aa$bb"),
                "{rendered}"
            );
            assert!(rendered.contains("<redacted>"), "{rendered}");
            assert!(rendered.contains(command.kind()), "{rendered}");
        }
        // A non-sensitive command renders its identifier and carries no verifier value; the
        // redaction marker only appears where a verifier actually exists.
        let non_secret = format!(
            "{:?}",
            LocalAdminCommand::CredentialRevoke {
                credential_id: "adm_1".into()
            }
        );
        assert!(non_secret.contains("credential_revoke"), "{non_secret}");
        assert!(!non_secret.contains("<redacted>"), "{non_secret}");

        let reply = LocalAdminReply {
            web_admin_token: Some("pbkdf2-sha256$600000$aa$bb".into()),
            ..LocalAdminReply::ok(&LocalAdminCommand::WebTokenCreate, "created")
        };
        let rendered = format!("{reply:?}");
        assert!(
            !rendered.contains("pbkdf2-sha256$600000$aa$bb"),
            "{rendered}"
        );
        assert!(rendered.contains("<redacted>"), "{rendered}");
    }
}
