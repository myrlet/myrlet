//! Execution of the `workers` command family: enrollment and Worker administration.

use std::io::Write;

use myrlet_client::Client;
use myrlet_protocol::{WorkerId, WorkerUpdateRequest};

use super::{render, render_result, runtime};
use crate::args::WorkersCommand;
use crate::output;
use crate::CliError;

type NativeClient = Client;

pub(super) async fn execute<W: Write>(
    client: &NativeClient,
    command: WorkersCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    match command {
        WorkersCommand::List => {
            let list = client.list_workers().await.map_err(runtime)?;
            render(stdout, &list, json, |out| output::worker_list(out, &list))
        }
        WorkersCommand::Show { id } => {
            let detail = client
                .get_worker(&WorkerId::new(id))
                .await
                .map_err(runtime)?;
            render(stdout, &detail, json, |out| {
                output::worker_detail(out, &detail)
            })
        }
        WorkersCommand::Enroll {
            ttl_seconds,
            suggested_worker_id,
        } => {
            let request = myrlet_protocol::CreateEnrollmentCodeRequest {
                ttl_seconds,
                suggested_worker_id: suggested_worker_id.map(WorkerId::new),
            };
            let response = client
                .create_enrollment_code(&request)
                .await
                .map_err(runtime)?;
            render(stdout, &response, json, |out| {
                output::enrollment(out, &response)
            })
        }
        WorkersCommand::Rotate { id } => {
            let response = client
                .rotate_worker(&WorkerId::new(id))
                .await
                .map_err(runtime)?;
            render(stdout, &response, json, |out| {
                output::rotate(out, &response)
            })
        }
        WorkersCommand::Revoke { id } => {
            let worker_id = WorkerId::new(id);
            client.revoke_worker(&worker_id).await.map_err(runtime)?;
            render_result(output::revoked(stdout, &worker_id, json))
        }
        WorkersCommand::Approve { id } => {
            let worker_id = WorkerId::new(id);
            client.approve_worker(&worker_id).await.map_err(runtime)?;
            render_result(output::approved(stdout, &worker_id, json))
        }
        WorkersCommand::Update {
            id,
            permission_tier,
            name,
            roles,
        } => {
            let worker_id = WorkerId::new(id);
            let request = WorkerUpdateRequest {
                permission_tier,
                name,
                roles,
            };
            let response = client
                .update_worker(&worker_id, &request)
                .await
                .map_err(runtime)?;
            render(stdout, &response, json, |out| {
                output::worker_updated(out, &response)
            })
        }
    }
}
