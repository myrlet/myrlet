//! Execution-local command dispatch when no resident Worker socket exists.

use std::io::Write;

use execution::read_result;
use protocol::{DeliverableOutcome, LocalCommand, LocalReply, ResultComparison};

use super::super::{render, Env};
use super::progress::report_progress_file;
use super::result::{local_result_text, sync_result};
use super::setup::{endpoint, local_record, open_store, report_error, setup_locked, worker_home};
use super::{attach, link};
use crate::output;
use crate::CliError;

/// Execute one execution-local command over direct Hub HTTP when no Worker socket exists.
pub(crate) async fn execute_local_direct<W: Write>(
    env: &Env<'_>,
    command: LocalCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let reply = match command {
        LocalCommand::Progress { task_id } => {
            let receipt = report_progress_file(env, &task_id).await?;
            LocalReply {
                operation: "progress".to_owned(),
                task_id: task_id.to_string(),
                local_receipt: true,
                hub_confirmed: Some(true),
                outcome: format!(
                    "Progress accepted for Round {} (duplicate: {})",
                    receipt.round_number, receipt.duplicate
                ),
                ..LocalReply::rejected_unknown("")
            }
        }
        LocalCommand::ResultSync { task_id } => {
            let receipt = sync_result(env, &task_id).await?;
            LocalReply {
                operation: "result_sync".to_owned(),
                task_id: task_id.to_string(),
                local_receipt: true,
                hub_confirmed: Some(true),
                outcome: format!(
                    "Task Result reconciled (cleared: {}, duplicate: {})",
                    receipt.cleared, receipt.duplicate
                ),
                hub_sha256: receipt.result_sha256,
                ..LocalReply::rejected_unknown("")
            }
        }
        LocalCommand::ResultStatus { task_id } => {
            let home = worker_home(env)?;
            let endpoint = endpoint(env, &home)?;
            let store = open_store(&home)?;
            let record = local_record(&store, &task_id)?;
            let local = local_result_text(&record)?;
            let hub = endpoint
                .reporter()
                .get_result(&task_id)
                .await
                .map_err(report_error)?;
            let outcome = match (&local, &hub.text) {
                (None, None) => ResultComparison::Absent,
                (Some(local), None) => {
                    let _ = local;
                    ResultComparison::MissingRemotely
                }
                (None, Some(_)) => ResultComparison::MissingLocally,
                (Some(local), Some(hub)) if local == hub => ResultComparison::Equal,
                (Some(_), Some(_)) => ResultComparison::Different,
            };
            LocalReply {
                operation: "result_status".to_owned(),
                task_id: task_id.to_string(),
                local_receipt: true,
                hub_confirmed: Some(true),
                outcome: outcome.as_str().to_owned(),
                hub_sha256: hub.result_sha256,
                local_sha256: local.as_deref().map(protocol::result_sha256),
                ..LocalReply::rejected_unknown("")
            }
        }
        LocalCommand::ResultCheck { task_id } => {
            let home = worker_home(env)?;
            endpoint(env, &home)?;
            let store = open_store(&home)?;
            let record = local_record(&store, &task_id)?;
            let local = read_result(&record.result_path());
            LocalReply {
                operation: "result_check".to_owned(),
                task_id: task_id.to_string(),
                local_receipt: true,
                hub_confirmed: None,
                outcome: "advisory only; warnings never block sync or finish".to_owned(),
                warnings: execution::check_markdown(&local),
                local_sha256: execution::local_result_text(&local).map(protocol::result_sha256),
                ..LocalReply::rejected_unknown("")
            }
        }
        LocalCommand::Attach { task_id, path } => {
            let receipt = attach(env, &task_id, &path).await?;
            LocalReply {
                operation: "attach".to_owned(),
                task_id: task_id.to_string(),
                local_receipt: true,
                hub_confirmed: Some(receipt.confirmed),
                outcome: if receipt.confirmed {
                    "the Hub verified and stored the Artifact".to_owned()
                } else {
                    "the Artifact upload is pending".to_owned()
                },
                deliverable_outcome: Some(if receipt.confirmed {
                    DeliverableOutcome::Confirmed
                } else {
                    DeliverableOutcome::Pending
                }),
                artifact_id: Some(receipt.artifact_id),
                ..LocalReply::rejected_unknown("")
            }
        }
        LocalCommand::Detach {
            task_id,
            artifact_id,
        } => {
            let (_lock, _, endpoint) = setup_locked(env)?;
            endpoint
                .reporter()
                .delete_artifact(None, &task_id, &artifact_id)
                .await
                .map_err(report_error)?;
            LocalReply {
                operation: "detach".to_owned(),
                task_id: task_id.to_string(),
                local_receipt: true,
                hub_confirmed: Some(true),
                outcome: "the Hub removed the Artifact".to_owned(),
                deliverable_outcome: Some(DeliverableOutcome::Confirmed),
                artifact_id: Some(artifact_id),
                ..LocalReply::rejected_unknown("")
            }
        }
        LocalCommand::Link {
            task_id,
            url,
            title,
        } => {
            let receipt = link(env, &task_id, &url, title).await?;
            LocalReply {
                operation: "link".to_owned(),
                task_id: task_id.to_string(),
                local_receipt: true,
                hub_confirmed: Some(true),
                outcome: "the Hub stored the Link".to_owned(),
                deliverable_outcome: Some(DeliverableOutcome::Confirmed),
                link_id: Some(receipt.link_id),
                ..LocalReply::rejected_unknown("")
            }
        }
        LocalCommand::Unlink { task_id, link_id } => {
            let (_lock, _, endpoint) = setup_locked(env)?;
            endpoint
                .reporter()
                .delete_link(None, &task_id, &link_id)
                .await
                .map_err(report_error)?;
            LocalReply {
                operation: "unlink".to_owned(),
                task_id: task_id.to_string(),
                local_receipt: true,
                hub_confirmed: Some(true),
                outcome: "the Hub removed the Link".to_owned(),
                deliverable_outcome: Some(DeliverableOutcome::Confirmed),
                link_id: Some(link_id),
                ..LocalReply::rejected_unknown("")
            }
        }
        _ => {
            return Err(CliError::Usage(
                "this command requires the local Worker control socket".to_owned(),
            ))
        }
    };
    render(stdout, &reply, json, |out| output::local_reply(out, &reply))
}
