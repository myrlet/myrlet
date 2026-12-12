//! Admin credential lifecycle: Device Authorization, per-device Admin CLI credentials, the
//! single shared Web login credential (random token or chosen passphrase), and browser
//! sessions (`authorization.md#admin-credential-lifecycle`).
//!
//! Every mutation runs inside the existing single writer transaction, so approval,
//! denial, expiry, redemption, revocation, and rotation are serialized. Only verifiers are
//! stored: SHA-256 for tokens and high-entropy sessions, PBKDF2-HMAC-SHA256 for a
//! passphrase. No plaintext secret ever reaches the database.

mod auth;
mod credentials;
mod device;
mod local;

pub const EVENT_ADMIN_CREDENTIAL_REVOKED: &str = "admin.credential_revoked";
pub const EVENT_ADMIN_WEB_TOKEN_CHANGED: &str = "admin.web_token_changed";

const CREDENTIAL_BYTES: usize = protocol::ADMIN_CREDENTIAL_BYTES;
const DEVICE_CODE_BYTES: usize = protocol::ADMIN_DEVICE_CODE_BYTES;

pub use auth::{
    authenticate_admin_bearer, authenticate_web_session, has_remote_admin, web_credential_verifier,
    AuthenticatedAdmin,
};
pub use credentials::{
    create_web_admin_session, delete_web_admin_session, list_admin_credentials,
    revoke_admin_credential, revoke_all_admin_credentials, rotate_web_admin_token,
    set_web_admin_password, set_web_admin_token,
};
pub(crate) use device::decide_device_request;
pub use device::{
    create_device_request, list_pending_device_requests, prune_device_requests, redeem_device_code,
};
pub use local::run_local_admin;
