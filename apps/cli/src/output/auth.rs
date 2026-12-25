//! Human rendering for `login`/`logout`/`whoami` and Hub-local Root replies.
//!
//! A newly issued Web Admin Token or Admin CLI credential is printed once to the terminal
//! and never persisted in logs.

use std::io::{self, Write};

use protocol::{IssueAdminCredentialResponse, LocalAdminReply, RotateWebAdminTokenResponse};

use super::to_json;

/// `login` success: the credential was validated and stored locally.
pub fn login_complete<W: Write>(
    out: &mut W,
    origin: &str,
    credential_id: &str,
    tier: Option<&str>,
    json: bool,
) -> io::Result<()> {
    if json {
        let mut payload = serde_json::json!({
            "hubOrigin": origin,
            "credentialId": credential_id,
        });
        if let Some(tier) = tier {
            payload["tier"] = serde_json::Value::String(tier.to_owned());
        }
        return to_json(out, &payload);
    }
    writeln!(out, "CLI/API credential stored for {origin}")?;
    writeln!(out, "  Credential ID: {credential_id}")?;
    if let Some(tier) = tier {
        writeln!(out, "  Tier:          {tier}")?;
    }
    writeln!(out, "  Stored at:     $MYRLET_HOME/credentials.json (0600)")
}

/// `whoami`.
pub fn status<W: Write>(
    out: &mut W,
    hub_origin: &str,
    credential_source: &str,
    credential_id: Option<&str>,
    worker_id: Option<&str>,
    tier: Option<&str>,
) -> io::Result<()> {
    writeln!(out, "Hub origin:    {hub_origin}")?;
    writeln!(out, "Credential:    {credential_source}")?;
    if let Some(credential_id) = credential_id {
        writeln!(out, "Credential ID: {credential_id}")?;
    }
    if let Some(worker_id) = worker_id {
        writeln!(out, "Worker ID:     {worker_id}")?;
    }
    if let Some(tier) = tier {
        writeln!(out, "Tier:          {tier}")?;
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

/// `list credentials` shows issued credentials so an operator can find the ID to revoke.
pub fn credential_list<W: Write>(
    out: &mut W,
    credentials: &[protocol::AdminCredentialSummary],
) -> io::Result<()> {
    if credentials.is_empty() {
        return writeln!(out, "No Admin CLI credentials are issued.");
    }
    writeln!(out, "CREDENTIAL ID | TIER | LABEL | CREATED AT (MS)")?;
    for credential in credentials {
        let label = credential.label.as_deref().unwrap_or("-");
        writeln!(
            out,
            "{}  {}  {}  {}",
            credential.credential_id,
            credential.tier.as_str(),
            super::sanitize_terminal(label),
            credential.created_at_ms
        )?;
    }
    Ok(())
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

/// Print one newly issued credential exactly once, including a copy-paste login command.
pub fn issued_credential<W: Write>(
    out: &mut W,
    issued: &IssueAdminCredentialResponse,
    hub_url: &str,
) -> io::Result<()> {
    writeln!(out, "Credential issued (shown once; store it now):")?;
    writeln!(out)?;
    writeln!(out, "  Credential ID: {}", issued.credential_id)?;
    writeln!(out, "  Tier:          {}", issued.tier.as_str())?;
    if let Some(label) = &issued.label {
        writeln!(out, "  Label:         {}", super::sanitize_terminal(label))?;
    }
    writeln!(out, "  Credential:    {}", issued.credential)?;
    writeln!(out)?;
    writeln!(
        out,
        "Store it with (paste the credential on stdin when prompted):"
    )?;
    writeln!(out, "  myrlet login --hub-url {hub_url}")?;
    Ok(())
}

/// A Hub-local Root reply, including a one-time issued token.
pub fn local_admin_reply<W: Write>(
    out: &mut W,
    reply: &LocalAdminReply,
    hub_url: &str,
) -> io::Result<()> {
    if let Some(issued) = &reply.admin_credential {
        return issued_credential(out, issued, hub_url);
    }
    if let Some(token) = reply.issued_token() {
        writeln!(out, "Web Admin Token (shown once; store it now):")?;
        writeln!(out)?;
        writeln!(out, "  {token}")?;
        writeln!(out)?;
        return Ok(());
    }
    if let Some(backup) = &reply.backup {
        writeln!(
            out,
            "Backup archive: {}",
            super::sanitize_terminal(&backup.output)
        )?;
        writeln!(out, "  Files:       {}", backup.files)?;
        writeln!(out, "  Bytes:       {}", backup.bytes)?;
        writeln!(out, "  SHA-256:     {}", backup.sha256)?;
        return Ok(());
    }
    if let Some(prune) = &reply.prune {
        if prune.dry_run {
            writeln!(out, "Prune dry run: no files or rows were changed")?;
        } else {
            writeln!(out, "Prune complete")?;
        }
        writeln!(out, "  Archive files:     {}", prune.files)?;
        writeln!(out, "  Idempotency keys:  {}", prune.idempotency_keys)?;
        writeln!(out, "  Bytes freed:       {}", prune.bytes_freed)?;
        return Ok(());
    }
    if !reply.credentials.is_empty() {
        return credential_list(out, &reply.credentials);
    }
    writeln!(out, "{}", reply.message)
}
