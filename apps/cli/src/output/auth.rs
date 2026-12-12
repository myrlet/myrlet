//! Human rendering for `login`/`logout`/`whoami` and Hub-local Root replies.
//!
//! A newly issued Web Admin Token is printed once to the terminal and never persisted;
//! the device code from `login` never appears here at all.

use std::io::{self, Write};

use protocol::{LocalAdminReply, RotateWebAdminTokenResponse};

use super::to_json;

/// Both device-side reads `list devices` shows: pending requests and issued credentials.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DevicesListView {
    pub(crate) requests: Vec<protocol::AdminDeviceRequestSummary>,
    pub(crate) credentials: Vec<protocol::AdminCredentialSummary>,
}

/// `login` start: the operator approves `requestId`/`userCode` elsewhere.
///
/// This is progress, never a result: under `--json` it goes to the error stream so `stdout`
/// holds exactly one JSON object (the outcome), while a human still sees the approval
/// instructions. It carries no device code and no credential.
pub fn login_started<W: Write + ?Sized>(
    out: &mut W,
    origin: &str,
    request_id: &str,
    user_code: &str,
    verification_url: &str,
) -> io::Result<()> {
    writeln!(out, "Device authorization requested at {origin}")?;
    writeln!(out, "  Request ID:  {request_id}")?;
    writeln!(out, "  User code:   {user_code}")?;
    writeln!(out, "  Verify at:   {verification_url}")?;
    writeln!(out)?;
    writeln!(
        out,
        "Approve this request from an existing Admin, the Web UI, or on the Hub host:"
    )?;
    writeln!(
        out,
        "  sudo env MYRLET_HOME=<hub-data-root> myrlet approve device:{request_id} --local"
    )?;
    writeln!(out)?;
    // End with a newline: under `--json` this progress shares `stderr` with a later
    // structured error object, which must begin on its own line.
    writeln!(out, "Waiting for approval…")
}

/// `login` success.
pub fn login_complete<W: Write>(
    out: &mut W,
    origin: &str,
    credential_id: &str,
    json: bool,
) -> io::Result<()> {
    if json {
        let payload = serde_json::json!({
            "hubOrigin": origin,
            "credentialId": credential_id,
        });
        return to_json(out, &payload);
    }
    writeln!(out, "Credential approved for {origin}")?;
    writeln!(out, "  Credential ID: {credential_id}")?;
    writeln!(out, "  Stored at:     $MYRLET_HOME/credentials.json (0600)")
}

/// `whoami`.
pub fn status<W: Write>(
    out: &mut W,
    hub_origin: &str,
    credential_source: &str,
    credential_id: Option<&str>,
) -> io::Result<()> {
    writeln!(out, "Hub origin:    {hub_origin}")?;
    writeln!(out, "Credential:    {credential_source}")?;
    if let Some(credential_id) = credential_id {
        writeln!(out, "Credential ID: {credential_id}")?;
    }
    Ok(())
}

/// `logout`.
pub fn logout<W: Write>(out: &mut W, removed: bool, json: bool) -> io::Result<()> {
    if json {
        return to_json(out, &serde_json::json!({ "removed": removed }));
    }
    if removed {
        writeln!(out, "Local Admin credential cleared.")
    } else {
        writeln!(out, "No local Admin credential to clear.")
    }
}

/// `list devices`: pending Device Authorization requests.
pub fn device_request_list<W: Write>(
    out: &mut W,
    requests: &[protocol::AdminDeviceRequestSummary],
) -> io::Result<()> {
    if requests.is_empty() {
        return writeln!(out, "No pending device authorization requests.");
    }
    writeln!(out, "REQUEST ID | USER CODE | EXPIRES AT (MS)")?;
    for request in requests {
        writeln!(
            out,
            "{}  {}  {}",
            request.request_id, request.user_code, request.expires_at_ms
        )?;
    }
    Ok(())
}

/// `list devices`: pending requests, then issued credentials (with the IDs to revoke).
pub(crate) fn devices_list<W: Write>(out: &mut W, view: &DevicesListView) -> io::Result<()> {
    device_request_list(out, &view.requests)?;
    writeln!(out)?;
    credential_list(out, &view.credentials)
}

/// `list devices` also shows issued credentials so an operator can find the ID to
/// revoke. Used by the Hub-local list, which pairs both reads in one operation.
pub fn credential_list<W: Write>(
    out: &mut W,
    credentials: &[protocol::AdminCredentialSummary],
) -> io::Result<()> {
    if credentials.is_empty() {
        return writeln!(out, "No Admin CLI credentials are issued.");
    }
    writeln!(out, "CREDENTIAL ID | CREATED AT (MS)")?;
    for credential in credentials {
        writeln!(
            out,
            "{}  {}",
            credential.credential_id, credential.created_at_ms
        )?;
    }
    Ok(())
}

/// `approve device:<request-id>`.
pub fn approved_device<W: Write>(out: &mut W, request_id: &str, json: bool) -> io::Result<()> {
    if json {
        let payload = serde_json::json!({ "requestId": request_id, "approval": "approved" });
        return to_json(out, &payload);
    }
    writeln!(out, "Approved device request {request_id}.")
}

/// `deny device:<request-id>`.
pub fn denied_device<W: Write>(out: &mut W, request_id: &str, json: bool) -> io::Result<()> {
    if json {
        let payload = serde_json::json!({ "requestId": request_id, "approval": "denied" });
        return to_json(out, &payload);
    }
    writeln!(out, "Denied device request {request_id}.")
}

/// `revoke credential:<credential-id>`.
pub fn revoked_credential<W: Write>(
    out: &mut W,
    credential_id: &str,
    json: bool,
) -> io::Result<()> {
    if json {
        let payload = serde_json::json!({ "credentialId": credential_id, "revoked": true });
        return to_json(out, &payload);
    }
    writeln!(out, "Revoked Admin credential {credential_id}.")
}

/// `rotate webtoken`: shows the new token exactly once.
pub fn rotated_web_token<W: Write>(
    out: &mut W,
    response: &RotateWebAdminTokenResponse,
) -> io::Result<()> {
    writeln!(out, "New Web Admin Token (shown once; store it now):")?;
    writeln!(out)?;
    writeln!(out, "  {}", response.web_admin_token)?;
    writeln!(out)?;
    writeln!(
        out,
        "Enter it on the Web login page. Every existing browser cookie is now rejected."
    )
}

/// A Hub-local Root reply, including a one-time issued token.
pub fn local_admin_reply<W: Write>(out: &mut W, reply: &LocalAdminReply) -> io::Result<()> {
    if let Some(token) = reply.issued_token() {
        writeln!(out, "Web Admin Token (shown once; store it now):")?;
        writeln!(out)?;
        writeln!(out, "  {token}")?;
        writeln!(out)?;
        return Ok(());
    }
    if !reply.requests.is_empty() {
        device_request_list(out, &reply.requests)?;
        if !reply.credentials.is_empty() {
            writeln!(out)?;
            credential_list(out, &reply.credentials)?;
        }
        return Ok(());
    }
    if !reply.credentials.is_empty() {
        return credential_list(out, &reply.credentials);
    }
    writeln!(out, "{}", reply.message)
}
