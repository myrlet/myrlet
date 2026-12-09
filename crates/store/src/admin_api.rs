//! Async `HubStore` facade for Admin credentials and Hub-local Root operations.

use protocol::{
    DeviceAuthorizationResponse, DeviceTokenResponse, HubEventEnvelope, LocalAdminCommand,
    LocalAdminReply,
};

use crate::admin::{self, AuthenticatedAdmin};
use crate::error::StoreError;

store_facade! {
    conn,
    /// Create one rate-limited pending Device Authorization request.
    create_device_request(verification_url: String, now_ms: i64)
        -> DeviceAuthorizationResponse
    {
        admin::create_device_request(conn, &verification_url, now_ms)
    }
    /// Poll or redeem one Device Authorization device code.
    redeem_device_code(hub_id: String, device_code: String, now_ms: i64)
        -> DeviceTokenResponse
    {
        admin::redeem_device_code(conn, &hub_id, &device_code, now_ms)
    }
    /// Pending, unexpired Device Authorization requests.
    list_pending_device_requests(now_ms: i64) -> Vec<protocol::AdminDeviceRequestSummary> {
        admin::list_pending_device_requests(conn, now_ms)
    }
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
    /// Approve or deny one pending request; emits no event of its own.
    pub async fn decide_device_request(
        &self,
        request_id: String,
        approve: bool,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        self.db
            .call(move |conn| {
                let tx = conn.transaction()?;
                let target = if approve { "approved" } else { "denied" };
                let changed = tx.execute(
                    "UPDATE admin_device_requests SET status = ?1 \
                     WHERE request_id = ?2 AND status = 'pending' AND expires_at_ms > ?3",
                    rusqlite::params![target, request_id, now_ms],
                )?;
                if changed == 0 {
                    return Err(StoreError::NotFound);
                }
                tx.commit()?;
                Ok(())
            })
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
    pub async fn run_local_admin(
        &self,
        command: LocalAdminCommand,
        now_ms: i64,
    ) -> Result<(LocalAdminReply, Vec<HubEventEnvelope>), StoreError> {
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

    /// Sweep terminal Device Authorization requests past their retention deadline.
    pub async fn prune_device_requests(
        &self,
        now_ms: i64,
        retention_ms: i64,
    ) -> Result<usize, StoreError> {
        self.db
            .call(move |conn| admin::prune_device_requests(conn, now_ms, retention_ms))
            .await
    }
}
