//! Hub-local Root operations. The caller has already verified the OS peer identity.

use rusqlite::Connection;

use protocol::{HubEventEnvelope, LocalAdminCommand, LocalAdminReply};

use crate::error::StoreError;

use super::auth::web_credential_verifier;
use super::credentials::{
    delete_credential, issue_admin_credential_with, list_admin_credentials,
    revoke_all_admin_credentials, set_web_admin_password, set_web_admin_token,
};

/// Execute one Hub-local Root operation. The caller has already verified the peer identity.
pub fn run_local_admin(
    conn: &mut Connection,
    command: &LocalAdminCommand,
    now_ms: i64,
) -> Result<(LocalAdminReply, Vec<HubEventEnvelope>), StoreError> {
    let mut events = Vec::new();
    let mut reply = LocalAdminReply::ok(command, "");
    match command {
        LocalAdminCommand::CredentialsList => {
            reply.credentials = list_admin_credentials(conn)?;
            reply.web_credential_exists = web_credential_verifier(conn)?.is_some();
            reply.message = "admin credentials".to_string();
        }
        LocalAdminCommand::CredentialIssue { tier, label } => {
            let (issued, event) = issue_admin_credential_with(conn, now_ms, *tier, label.clone())?;
            events.push(event);
            reply.admin_credential = Some(issued);
            reply.message =
                "Admin CLI credential issued; store it now, it is not shown again".into();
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
        LocalAdminCommand::Backup { .. } => {
            return Err(StoreError::internal(
                "a backup runs before the store writer; this path never handles it",
            ));
        }
        LocalAdminCommand::Prune { .. } => {
            return Err(StoreError::internal(
                "a prune requires the archive root; this path never handles it",
            ));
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
