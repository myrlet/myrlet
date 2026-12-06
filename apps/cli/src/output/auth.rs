//! Human rendering for the `auth` and Hub-local Root command families.
//!
//! A newly issued Web Admin Token is printed once to the terminal and never persisted;
//! the device code from `auth login` never appears here at all.

use std::io::{self, Write};

use myrlet_protocol::{
    AdminCredentialListResponse, AdminDeviceRequestListResponse, LocalAdminReply,
    RotateWebAdminTokenResponse,
};

/// `auth login` start: the operator approves `requestId`/`userCode` elsewhere.
pub fn login_started<W: Write>(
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
        "  sudo env MYRLET_HOME=<hub-data-root> myrlet auth local devices approve {request_id}"
    )?;
    writeln!(out)?;
    writeln!(out, "Waiting for approval…")
}

/// `auth login` success.
pub fn login_complete<W: Write>(
    out: &mut W,
    origin: &str,
    credential_id: &str,
    _json: bool,
) -> io::Result<()> {
    writeln!(out, "Credential approved for {origin}")?;
    writeln!(out, "  Credential ID: {credential_id}")?;
    writeln!(out, "  Stored at:     $MYRLET_HOME/credentials.json (0600)")
}

/// `auth status`.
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

/// `auth logout`.
pub fn logout<W: Write>(out: &mut W, removed: bool, _json: bool) -> io::Result<()> {
    if removed {
        writeln!(out, "Local Admin credential cleared.")
    } else {
        writeln!(out, "No local Admin credential to clear.")
    }
}

/// `auth devices list`: pending Device Authorization requests.
pub fn device_request_list<W: Write>(
    out: &mut W,
    response: &AdminDeviceRequestListResponse,
) -> io::Result<()> {
    if response.requests.is_empty() {
        return writeln!(out, "No pending device authorization requests.");
    }
    writeln!(out, "REQUEST ID | USER CODE | EXPIRES AT (MS)")?;
    for request in &response.requests {
        writeln!(
            out,
            "{}  {}  {}",
            request.request_id, request.user_code, request.expires_at_ms
        )?;
    }
    Ok(())
}

/// `auth devices approve`.
pub fn approved_device<W: Write>(out: &mut W, request_id: &str, _json: bool) -> io::Result<()> {
    writeln!(out, "Approved device request {request_id}.")
}

/// `auth devices deny`.
pub fn denied_device<W: Write>(out: &mut W, request_id: &str, _json: bool) -> io::Result<()> {
    writeln!(out, "Denied device request {request_id}.")
}

/// `auth devices revoke`.
pub fn revoked_credential<W: Write>(
    out: &mut W,
    credential_id: &str,
    _json: bool,
) -> io::Result<()> {
    writeln!(out, "Revoked Admin credential {credential_id}.")
}

/// `auth web-token rotate`: shows the new token exactly once.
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

/// `auth local ...`: the local Root reply, including a one-time issued token.
pub fn local_admin_reply<W: Write>(out: &mut W, reply: &LocalAdminReply) -> io::Result<()> {
    if let Some(token) = reply.issued_token() {
        writeln!(out, "Web Admin Token (shown once; store it now):")?;
        writeln!(out)?;
        writeln!(out, "  {token}")?;
        writeln!(out)?;
        return Ok(());
    }
    if !reply.requests.is_empty() {
        writeln!(out, "REQUEST ID | USER CODE | EXPIRES AT (MS)")?;
        for request in &reply.requests {
            writeln!(
                out,
                "{}  {}  {}",
                request.request_id, request.user_code, request.expires_at_ms
            )?;
        }
        return Ok(());
    }
    if !reply.credentials.is_empty() {
        writeln!(out, "CREDENTIAL ID | CREATED AT (MS)")?;
        for credential in &reply.credentials {
            writeln!(
                out,
                "{}  {}",
                credential.credential_id, credential.created_at_ms
            )?;
        }
        return Ok(());
    }
    writeln!(out, "{}", reply.message)
}

/// `auth devices list` credentials view is exposed through `auth devices list` only for
/// device requests; the credential list shares the same rendering shape.
pub fn credential_list<W: Write>(
    out: &mut W,
    response: &AdminCredentialListResponse,
) -> io::Result<()> {
    if response.credentials.is_empty() {
        return writeln!(out, "No Admin CLI credentials are issued.");
    }
    writeln!(out, "CREDENTIAL ID | CREATED AT (MS)")?;
    for credential in &response.credentials {
        writeln!(
            out,
            "{}  {}",
            credential.credential_id, credential.created_at_ms
        )?;
    }
    Ok(())
}
