//! Administration lifecycle: enrollment, Worker approval/rotation/revocation, and Admin
//! device/credential/Web-token operations over the Hub API.
//!
//! Hub-local Root variants are dispatched over `hub/admin.sock` by the executor before this
//! module runs; they are never translated into HTTP.

use std::io::Write;

use protocol::{ApiCredentialTier, IssueAdminCredentialRequest};

use super::{authorize, authorize_admin, render, render_result, runtime, workers, Env};
use crate::args::AuthCommand;
use crate::output;
use crate::CliError;

pub(super) async fn execute<W: Write>(
    env: &Env<'_>,
    command: AuthCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    match command {
        AuthCommand::Enroll {
            ttl_seconds,
            suggested_worker_id,
            auto_approve,
        } => {
            let client = authorize(env, true).await?;
            workers::enroll(
                &client,
                ttl_seconds,
                suggested_worker_id,
                auto_approve,
                json,
                stdout,
            )
            .await
        }
        AuthCommand::ApproveWorker { id } => {
            let client = authorize(env, true).await?;
            workers::approve(&client, id, json, stdout).await
        }
        AuthCommand::RotateWorker { id } => {
            let client = authorize(env, true).await?;
            workers::rotate(&client, id, json, stdout).await
        }
        AuthCommand::RevokeWorker { id } => {
            let client = authorize(env, true).await?;
            workers::revoke(&client, id, json, stdout).await
        }
        AuthCommand::RotateWebToken { local: false } => {
            let admin = authorize_admin(env).await?;
            let response = admin.rotate_web_token().await.map_err(runtime)?;
            render(stdout, &response, json, |out| {
                output::rotated_web_token(out, &response)
            })
        }
        AuthCommand::RevokeCredential {
            credential_id,
            local: false,
        } => {
            let admin = authorize_admin(env).await?;
            admin
                .revoke_credential(&credential_id)
                .await
                .map_err(runtime)?;
            render_result(output::revoked_credential(stdout, &credential_id, json))
        }
        // Login, logout, whoami, Hub-local Root, and passphrase commands are dispatched by
        // the executor before this module runs, so they never reach here.
        _ => Err(CliError::Runtime(
            "internal error: auth command was not dispatched over the Hub".into(),
        )),
    }
}

/// `create credential` over HTTP as an authenticated Admin.
pub(super) async fn create_credential<W: Write>(
    env: &Env<'_>,
    tier: ApiCredentialTier,
    label: Option<String>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let admin = authorize_admin(env).await?;
    let request = IssueAdminCredentialRequest {
        tier: Some(tier),
        label,
    };
    let issued = admin.issue_credential(&request).await.map_err(runtime)?;
    let hub_url = protocol::canonical_origin(env.hub_url).unwrap_or_else(|| env.hub_url.to_owned());
    render(stdout, &issued, json, |out| {
        output::issued_credential(out, &issued, &hub_url)
    })
}

/// `list credentials`: issued Admin CLI credentials.
pub(super) async fn credentials_list<W: Write>(
    env: &Env<'_>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let admin = authorize_admin(env).await?;
    let credentials = admin.list_credentials().await.map_err(runtime)?;
    render(stdout, &credentials.credentials, json, |out| {
        output::auth::credential_list(out, &credentials.credentials)
    })
}
