//! Async `HubStore` facade for Admin credentials and Hub-local Root operations.

use protocol::{HubEventEnvelope, LocalAdminCommand, LocalAdminReply};

use crate::admin::{self, AuthenticatedAdmin};
use crate::error::StoreError;

store_facade! {
    conn,
    /// Issued Admin CLI credentials.
    list_admin_credentials() -> Vec<protocol::AdminCredentialSummary> {
        admin::list_admin_credentials(conn)
    }
    /// Authenticate an Admin CLI bearer credential.
    authenticate_admin_bearer(token: String) -> Option<AuthenticatedAdmin> {
        admin::authenticate_admin_bearer(conn, &token)
    }
    /// Read the one Web login credential verifier (token hash or passphrase verifier).
    web_credential_verifier() -> Option<String> {
        admin::web_credential_verifier(conn)
    }
    /// Authenticate one opaque browser session cookie credential.
    authenticate_web_session(session: String) -> Option<AuthenticatedAdmin> {
        admin::authenticate_web_session(conn, &session)
    }
    /// Issue one browser session if the stored Web credential still matches the verified one.
    create_web_admin_session(expected_verifier: String, now_ms: i64) -> Option<String> {
        admin::create_web_admin_session(conn, &expected_verifier, now_ms)
    }
    /// End one browser session server-side and emit its invalidation when it existed.
    delete_web_admin_session(session: String, now_ms: i64)
        -> (bool, Option<HubEventEnvelope>)
    {
        admin::delete_web_admin_session(conn, &session, now_ms)
    }
    /// Whether any remote Admin credential currently grants access.
    has_remote_admin() -> bool { admin::has_remote_admin(conn) }
}

impl crate::HubStore {
    /// Issue one new per-device CLI/API credential; the secret is returned once.
    pub async fn issue_admin_credential(
        &self,
        now_ms: i64,
    ) -> Result<(protocol::IssueAdminCredentialResponse, HubEventEnvelope), StoreError> {
        self.issue_admin_credential_with(protocol::ApiCredentialTier::Admin, None, now_ms)
            .await
    }

    /// Issue one new per-device CLI/API credential with an explicit tier and label.
    pub async fn issue_admin_credential_with(
        &self,
        tier: protocol::ApiCredentialTier,
        label: Option<String>,
        now_ms: i64,
    ) -> Result<(protocol::IssueAdminCredentialResponse, HubEventEnvelope), StoreError> {
        self.db
            .call(move |conn| admin::issue_admin_credential_with(conn, now_ms, tier, label))
            .await
    }

    /// Revoke one Admin CLI credential; the caller's own credential is refused.
    pub async fn revoke_admin_credential(
        &self,
        credential_id: String,
        own_credential_id: Option<String>,
        now_ms: i64,
    ) -> Result<HubEventEnvelope, StoreError> {
        self.db
            .call(move |conn| {
                admin::revoke_admin_credential(
                    conn,
                    &credential_id,
                    own_credential_id.as_deref(),
                    now_ms,
                )
            })
            .await
    }

    /// Rotate the Web Admin Token from an authenticated Admin CLI credential.
    pub async fn rotate_web_admin_token(
        &self,
        now_ms: i64,
    ) -> Result<(String, HubEventEnvelope), StoreError> {
        self.db
            .call(move |conn| admin::rotate_web_admin_token(conn, now_ms))
            .await
    }

    /// Run one Hub-local Root operation from the already verified local socket.
    ///
    /// A backup runs on its own read-only connection and never holds the single writer
    /// permit, so live Hub writes proceed while the snapshot is copied.
    pub async fn run_local_admin(
        &self,
        command: LocalAdminCommand,
        now_ms: i64,
    ) -> Result<(LocalAdminReply, Vec<HubEventEnvelope>), StoreError> {
        if let LocalAdminCommand::Backup { output } = &command {
            let hub_dir = self.hub_dir.clone().ok_or_else(|| {
                StoreError::internal("a backup requires a file-backed Hub database")
            })?;
            let output = std::path::PathBuf::from(output);
            let _backup = self.backup_gate.read().await;
            let summary = tokio::task::spawn_blocking(move || {
                crate::backup::create_backup(&hub_dir, &output, now_ms)
            })
            .await
            .map_err(|error| StoreError::internal(format!("backup task failed: {error}")))?
            .map_err(|error| StoreError::InvalidInput(error.to_string()))?;
            let mut reply =
                LocalAdminReply::ok(&command, format!("backup written to {}", summary.output));
            reply.backup = Some(summary);
            return Ok((reply, Vec::new()));
        }
        if let LocalAdminCommand::Prune {
            older_than_ms,
            dry_run,
        } = &command
        {
            let summary = self.prune(*older_than_ms, *dry_run, now_ms).await?;
            let message = prune_message(&summary);
            let mut reply = LocalAdminReply::ok(&command, message);
            reply.prune = Some(summary);
            return Ok((reply, Vec::new()));
        }
        self.db
            .call(move |conn| admin::run_local_admin(conn, &command, now_ms))
            .await
    }

    /// Seed one Admin CLI credential into a database file before any Hub opens it
    /// (test-support only). Creates the current schema when the file is fresh.
    #[cfg(feature = "test-support")]
    pub fn seed_admin_credential_on_disk(
        db_path: &std::path::Path,
        credential_id: &str,
        token: &str,
    ) -> Result<(), crate::StoreError> {
        crate::test_support::seed_admin_credential_on_disk(db_path, credential_id, token)
    }

    /// Seed one Admin CLI credential with an explicit token value (test-support only).
    #[cfg(any(test, feature = "test-support"))]
    pub async fn seed_admin_credential(
        &self,
        credential_id: String,
        token: String,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        self.db
            .call(move |conn| {
                conn.execute(
                    "INSERT OR REPLACE INTO admin_credentials \
                     (credential_id, token_sha256, created_at_ms) VALUES (?1, ?2, ?3)",
                    rusqlite::params![
                        credential_id,
                        protocol::sha256_hex(token.as_bytes()),
                        now_ms
                    ],
                )?;
                Ok(())
            })
            .await
    }
}

fn prune_message(summary: &protocol::PruneSummary) -> String {
    if summary.dry_run {
        format!(
            "dry run: would remove {} archive file(s) and {} expired idempotency key(s), freeing {} archive byte(s)",
            summary.files, summary.idempotency_keys, summary.bytes_freed
        )
    } else {
        format!(
            "pruned {} archive file(s) and {} expired idempotency key(s); freed {} byte(s)",
            summary.files, summary.idempotency_keys, summary.bytes_freed
        )
    }
}
