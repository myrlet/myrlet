//! Execution of Worker reads and attribute updates.

use std::io::Write;

use client::Client;
use protocol::WorkerUpdateRequest;

use super::{parse_worker_id, render, runtime};
use crate::args::UpdateCommand;
use crate::output;
use crate::CliError;

pub(super) async fn list<W: Write>(
    client: &Client,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let list = client.list_workers().await.map_err(runtime)?;
    render(stdout, &list, json, |out| output::worker_list(out, &list))
}

pub(super) async fn show<W: Write>(
    client: &Client,
    id: String,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let detail = client
        .get_worker(&parse_worker_id(&id)?)
        .await
        .map_err(runtime)?;
    render(stdout, &detail, json, |out| {
        output::worker_detail(out, &detail)
    })
}

pub(super) async fn update<W: Write>(
    client: &Client,
    command: UpdateCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let UpdateCommand::Worker {
        id,
        permission_tier,
        name,
        draining,
    } = command
    else {
        return Err(CliError::Runtime(
            "internal error: non-Worker update routed to Worker execution".into(),
        ));
    };
    let request = WorkerUpdateRequest {
        permission_tier,
        name,
        draining,
    };
    let response = client
        .update_worker(&parse_worker_id(&id)?, &request)
        .await
        .map_err(runtime)?;
    render(stdout, &response, json, |out| {
        output::worker_updated(out, &response)
    })
}

/// `enroll`: issue a one-time pairing code (Admin bootstrap).
pub(super) async fn enroll<W: Write>(
    client: &Client,
    ttl_seconds: Option<u64>,
    suggested_worker_id: Option<String>,
    auto_approve: bool,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let request = protocol::CreateEnrollmentCodeRequest {
        ttl_seconds,
        suggested_worker_id: suggested_worker_id
            .as_deref()
            .map(parse_worker_id)
            .transpose()?,
        auto_approve,
    };
    let response = client
        .create_enrollment_code(&request)
        .await
        .map_err(runtime)?;
    render(stdout, &response, json, |out| {
        output::enrollment(out, &response)
    })
}

/// `approve worker:<id>`: admit a pending Worker to scheduling.
pub(super) async fn approve<W: Write>(
    client: &Client,
    id: String,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let worker_id = parse_worker_id(&id)?;
    client.approve_worker(&worker_id).await.map_err(runtime)?;
    super::render_result(output::approved(stdout, &worker_id, json))
}

/// `rotate worker:<id>`: rotate a Worker credential.
pub(super) async fn rotate<W: Write>(
    client: &Client,
    id: String,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let response = client
        .rotate_worker(&parse_worker_id(&id)?)
        .await
        .map_err(runtime)?;
    render(stdout, &response, json, |out| {
        output::rotate(out, &response)
    })
}

/// `revoke worker:<id>`: revoke a Worker credential.
pub(super) async fn revoke<W: Write>(
    client: &Client,
    id: String,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let worker_id = parse_worker_id(&id)?;
    client.revoke_worker(&worker_id).await.map_err(runtime)?;
    super::render_result(output::revoked(stdout, &worker_id, json))
}
