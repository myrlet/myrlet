//! Administration lifecycle: enrollment, Worker approval/rotation/revocation, and Admin
//! device/credential/Web-token operations over the Hub API.
//!
//! Hub-local Root variants are dispatched over `hub/admin.sock` by the executor before this
//! module runs; they are never translated into HTTP.

use std::io::Write;

use super::{authorize, authorize_admin, render, render_result, runtime, workers, Env};
use crate::args::AuthCommand;
use crate::output;
use crate::output::auth::DevicesListView;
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
        } => {
            let client = authorize(env, true).await?;
            workers::enroll(&client, ttl_seconds, suggested_worker_id, json, stdout).await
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
        AuthCommand::ApproveDevice {
            request_id,
            local: false,
        } => {
            let admin = authorize_admin(env).await?;
            admin
                .approve_device_request(&request_id)
                .await
                .map_err(runtime)?;
            render_result(output::approved_device(stdout, &request_id, json))
        }
        AuthCommand::DenyDevice {
            request_id,
            local: false,
        } => {
            let admin = authorize_admin(env).await?;
            admin
                .deny_device_request(&request_id)
                .await
                .map_err(runtime)?;
            render_result(output::denied_device(stdout, &request_id, json))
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
        AuthCommand::ApproveDevice { local: true, .. }
        | AuthCommand::DenyDevice { local: true, .. }
        | AuthCommand::RotateWebToken { local: true }
        | AuthCommand::RotateWebPassword
        | AuthCommand::RevokeCredential { local: true, .. }
        | AuthCommand::RevokeAll => Err(CliError::Runtime(
            "internal error: Local Root command was not dispatched over the socket".into(),
        )),
        AuthCommand::Login | AuthCommand::Logout | AuthCommand::Whoami => Err(CliError::Runtime(
            "internal error: auth command was not dispatched".into(),
        )),
    }
}

/// `list devices`: pending Device Authorization requests and issued Admin CLI credentials.
pub(super) async fn devices_list<W: Write>(
    env: &Env<'_>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let admin = authorize_admin(env).await?;
    let requests = admin.list_device_requests().await.map_err(runtime)?;
    let credentials = admin.list_credentials().await.map_err(runtime)?;
    let view = DevicesListView {
        requests: requests.requests,
        credentials: credentials.credentials,
    };
    render(stdout, &view, json, |out| {
        output::auth::devices_list(out, &view)
    })
}
