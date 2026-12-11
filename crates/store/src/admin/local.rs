//! Hub-local Root operations. The caller has already verified the OS peer identity.

use rusqlite::Connection;

use protocol::{HubEventEnvelope, LocalAdminCommand, LocalAdminReply};

use crate::error::StoreError;

use super::auth::web_credential_verifier;
use super::credentials::{
    delete_credential, list_admin_credentials, revoke_all_admin_credentials,
    set_web_admin_password, set_web_admin_token,
};
use super::device::{decide_device_request, list_pending_device_requests};

/// Execute one Hub-local Root operation. The caller has already verified the peer identity.
pub fn run_local_admin(
    conn: &mut Connection,
    command: &LocalAdminCommand,
    now_ms: i64,
) -> Result<(LocalAdminReply, Vec<HubEventEnvelope>), StoreError> {
    let mut events = Vec::new();
    let mut reply = LocalAdminReply::ok(command, "");
    match command {
        LocalAdminCommand::DeviceRequestsList | LocalAdminCommand::DevicesList => {
            reply.requests = list_pending_device_requests(conn, now_ms)?;
            reply.web_credential_exists = web_credential_verifier(conn)?.is_some();
            if matches!(command, LocalAdminCommand::DevicesList) {
                reply.credentials = list_admin_credentials(conn)?;
            }
            reply.message = "device requests".to_string();
        }
        LocalAdminCommand::DeviceRequestApprove { request_id } => {
            let tx = conn.transaction()?;
            decide_device_request(&tx, request_id, true, now_ms)?;
            tx.commit()?;
            reply.message = "approved".to_string();
        }
        LocalAdminCommand::DeviceRequestDeny { request_id } => {
            let tx = conn.transaction()?;
            decide_device_request(&tx, request_id, false, now_ms)?;
            tx.commit()?;
            reply.message = "denied".to_string();
        }
        LocalAdminCommand::CredentialsList => {
            reply.credentials = list_admin_credentials(conn)?;
            reply.message = "admin credentials".to_string();
        }
        LocalAdminCommand::CredentialRevoke { credential_id } => {
            let tx = conn.transaction()?;
            let event =
                delete_credential(&tx, credential_id, now_ms)?.ok_or(StoreError::NotFound)?;
            tx.commit()?;
            events.push(event);
            reply.message = "revoked".to_string();
        }
        LocalAdminCommand::RevokeAll => {
            events = revoke_all_admin_credentials(conn, now_ms)?;
            reply.message = "revoked all remote admin credentials".to_string();
        }
        LocalAdminCommand::WebTokenCreate | LocalAdminCommand::WebTokenRotate => {
            let create_only = matches!(command, LocalAdminCommand::WebTokenCreate);
            let (token, event) = set_web_admin_token(conn, create_only, now_ms)?;
            events.push(event);
            reply.web_admin_token = Some(token);
            reply.message = "web admin token issued; store it now, it is not shown again".into();
        }
        LocalAdminCommand::WebPasswordCreate { verifier }
        | LocalAdminCommand::WebPasswordRotate { verifier } => {
            let create_only = matches!(command, LocalAdminCommand::WebPasswordCreate { .. });
            let event = set_web_admin_password(conn, verifier, create_only, now_ms)?;
            events.push(event);
            reply.message = if create_only {
                "web login password set; sign in with it at the Web UI".into()
            } else {
                "web login password rotated; every existing browser session is signed out".into()
            };
        }
    }
    Ok((reply, events))
}
