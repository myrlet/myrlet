//! Execution of the `workers` command family: enrollment and Worker administration.

use std::io::Write;

use myrlet_client::{Client, NativeTransport};
use myrlet_protocol::{WorkerId, WorkerUpdateRequest};

use super::{render, runtime};
use crate::args::Command;
use crate::output;
use crate::CliError;

type NativeClient = Client<NativeTransport>;

pub(super) async fn execute<W: Write>(
    client: &NativeClient,
    command: Command,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    match command {
        Command::WorkersList => {
            let list = client.list_workers().await.map_err(runtime)?;
            render(output::worker_list(stdout, &list, json))
        }
        Command::WorkersShow { id } => {
            let detail = client
                .get_worker(&WorkerId::new(id))
                .await
                .map_err(runtime)?;
            render(output::worker_detail(stdout, &detail, json))
        }
        Command::WorkersEnroll {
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
            render(output::enrollment(stdout, &response, json))
        }
        Command::WorkersRotate { id } => {
            let response = client
                .rotate_worker(&WorkerId::new(id))
                .await
                .map_err(runtime)?;
            render(output::rotate(stdout, &response, json))
        }
        Command::WorkersRevoke { id } => {
            let worker_id = WorkerId::new(id);
            client.revoke_worker(&worker_id).await.map_err(runtime)?;
            render(output::revoked(stdout, &worker_id, json))
        }
        Command::WorkersApprove { id } => {
            let worker_id = WorkerId::new(id);
            client.approve_worker(&worker_id).await.map_err(runtime)?;
            render(output::approved(stdout, &worker_id, json))
        }
        Command::WorkersUpdate {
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
            render(output::worker_updated(stdout, &response, json))
        }
        _ => unreachable!("only workers commands reach the workers executor"),
    }
}
