//! Owner-only Unix-socket control channel for `myrlet done` and `myrlet result ...`.
//!
//! The CLI never talks to the Hub for execution-local operations. Each request names one
//! Task ID; the Worker resolves its own recorded paths, rereads local content, and decides
//! what to reconcile. A request for a Task this Worker never registered is rejected, so a
//! late or duplicate command cannot touch a newer Task.

use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use execution::{check_markdown, local_result_text, read_result, LocalTaskRecord};
use protocol::{
    encode_reply, result_sha256, ControlOperation, ControlOutcome, ControlReason, LocalCommand,
    LocalReply, ResultComparison, TaskControlPayload, TaskId,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::context;
use super::progress::ProgressOutcome;
use super::results::ResultSyncError;
use super::{RuntimeCore, RuntimeError};
use worker_sdk::reporting::ReportError;

/// One control request is a single small JSON line naming a Task ID. Bound the line so a
/// local client cannot make the Worker buffer an unbounded request.
const MAX_CONTROL_REQUEST_BYTES: usize = 8 * 1024;
/// Bound concurrent clients so accepted sockets cannot grow an unbounded task set.
const MAX_CONTROL_CONNECTIONS: usize = 64;

/// Bind the private control socket and serve requests until the process exits.
///
/// A bind or permission failure is returned to the runtime, which stops the Worker instead
/// of serving a control socket whose owner-only protection was never established.
pub(super) async fn serve(core: Arc<RuntimeCore>, socket_path: &Path) -> Result<(), RuntimeError> {
    protocol::remove_stale_socket(socket_path).map_err(|source| RuntimeError::ControlSocket {
        path: socket_path.to_path_buf(),
        source,
    })?;
    let listener =
        UnixListener::bind(socket_path).map_err(|source| RuntimeError::ControlSocket {
            path: socket_path.to_path_buf(),
            source,
        })?;
    if let Err(source) =
        std::fs::set_permissions(socket_path, std::fs::Permissions::from_mode(0o600))
    {
        // Remove the socket before failing: an owner-only socket is required, so the Worker
        // must never continue serving one that still has the default mode.
        let _ = protocol::remove_stale_socket(socket_path);
        return Err(RuntimeError::ControlSocket {
            path: socket_path.to_path_buf(),
            source,
        });
    }
    let connections = Arc::new(Semaphore::new(MAX_CONTROL_CONNECTIONS));
    loop {
        match accept_connection(&listener, &connections).await {
            Ok(Some((stream, permit))) => {
                let core = Arc::clone(&core);
                tokio::spawn(async move {
                    let _permit = permit;
                    handle(core, stream).await;
                });
            }
            Ok(None) => {}
            Err(error) => tracing::debug!(%error, "control connection failed"),
        }
    }
}

/// Accept one client only while this process holds a connection permit.
///
/// An over-limit socket is accepted and closed immediately rather than queued behind the
/// existing clients.
async fn accept_connection(
    listener: &UnixListener,
    connections: &Arc<Semaphore>,
) -> io::Result<Option<(UnixStream, OwnedSemaphorePermit)>> {
    let (stream, _) = listener.accept().await?;
    match Arc::clone(connections).try_acquire_owned() {
        Ok(permit) => Ok(Some((stream, permit))),
        Err(_) => {
            drop(stream);
            Ok(None)
        }
    }
}

/// Serve one CLI request under the shared request bound and write one JSON reply line.
async fn handle(core: Arc<RuntimeCore>, stream: UnixStream) {
    match tokio::time::timeout(worker_sdk::tls::HTTP_TIMEOUT, handle_request(core, stream)).await {
        Ok(()) => {}
        Err(_) => tracing::debug!("control request exceeded the request timeout"),
    }
}

async fn handle_request(core: Arc<RuntimeCore>, stream: UnixStream) {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half).take(MAX_CONTROL_REQUEST_BYTES as u64);
    let mut line = String::new();
    let reply = match reader.read_line(&mut line).await {
        Ok(0) => return,
        Ok(_) => match protocol::parse_request(&line) {
            Ok(command) => answer(&core, command).await,
            Err(error) => LocalReply::rejected_unknown(error.to_string()),
        },
        Err(error) => {
            tracing::debug!(%error, "control request could not be read");
            return;
        }
    };
    // A builder already keeps context replies under the bound; this final check covers
    // every other operation and turns a programming error into an explicit rejection
    // rather than an oversized line the CLI cannot decode.
    let bytes = match encode_reply(&reply) {
        Ok(bytes) => bytes,
        Err(error) => {
            tracing::error!(%error, "control reply exceeded the local bound");
            let fallback = LocalReply::rejected_unknown(format!(
                "control reply could not be encoded: {error}"
            ));
            let Ok(bytes) = encode_reply(&fallback) else {
                tracing::error!("could not encode control rejection");
                return;
            };
            bytes
        }
    };
    if let Err(error) = write_half.write_all(&bytes).await {
        tracing::debug!(%error, "control reply could not be written");
        return;
    }
    if let Err(error) = write_half.write_all(b"\n").await {
        tracing::debug!(%error, "control reply terminator could not be written");
        return;
    }
    if let Err(error) = write_half.flush().await {
        tracing::debug!(%error, "control reply could not be flushed");
    }
}

/// Resolve one command against the local store and local files.
async fn answer(core: &Arc<RuntimeCore>, command: LocalCommand) -> LocalReply {
    let task_id = command.task_id().clone();
    // A process can invoke the bootstrap command as soon as stdin closes. Wait for its
    // admission write so Context cannot expose a missing Round path after successful spawn.
    if let Some(entry) = core.registry.get(&task_id) {
        drop(entry.admission.lock().await);
    }
    let Some(record) = core.store.get(&task_id) else {
        return LocalReply::rejected(
            &command,
            "no locally recorded Task has this ID on this Worker",
        );
    };
    match command {
        LocalCommand::Context { .. } => match context::build_context(&record) {
            Ok(ctx) => context::context_reply(&command, ctx)
                .unwrap_or_else(|error| LocalReply::rejected(&command, error)),
            Err(error) => LocalReply::rejected(&command, error),
        },
        LocalCommand::Progress { .. } => progress_sync(core, &command, &task_id).await,
        LocalCommand::Done { close, .. } => {
            if close {
                done_with_close(core, &command, &task_id).await
            } else {
                if core.session.connection_id().is_none() {
                    return LocalReply::rejected(
                        &command,
                        "no live Hub connection; sync will resume",
                    );
                }
                // `done` requests reconciliation; it never authorizes Finish, which remains
                // the Worker's own observation of the Harness process ending.
                match core.sync_result_now(&task_id).await {
                    Ok(sha) => LocalReply {
                        hub_confirmed: Some(true),
                        local_sha256: sha.clone(),
                        hub_sha256: sha,
                        outcome: "the Hub holds the current result".into(),
                        ..LocalReply::accepted(&command, "")
                    },
                    Err(ResultSyncError::Hub(ReportError::StaleWrite(_))) => LocalReply::rejected(
                        &command,
                        "the Hub refused this connection token; reconnect and retry",
                    ),
                    Err(error) => LocalReply {
                        hub_confirmed: Some(false),
                        outcome: format!("the Hub did not confirm yet: {error}"),
                        ..LocalReply::accepted(&command, "")
                    },
                }
            }
        }
        LocalCommand::ResultCheck { .. } => {
            let local = read_result(&record.result_path());
            let warnings = check_markdown(&local);
            LocalReply {
                local_sha256: local_result_text(&local).map(result_sha256),
                warnings,
                outcome: "advisory only; warnings never block sync or finish".into(),
                ..LocalReply::accepted(&command, "")
            }
        }
        LocalCommand::ResultSync { .. } => {
            if core.session.connection_id().is_none() {
                return LocalReply::rejected(&command, "no live Hub connection; retry later");
            }
            match core.sync_result_now(&task_id).await {
                Ok(sha) => LocalReply {
                    hub_confirmed: Some(true),
                    local_sha256: sha.clone(),
                    hub_sha256: sha,
                    outcome: "the Hub holds the current local result".into(),
                    ..LocalReply::accepted(&command, "")
                },
                Err(ResultSyncError::Hub(ReportError::StaleWrite(_))) => LocalReply::rejected(
                    &command,
                    "the Hub refused this connection token; reconnect and retry",
                ),
                Err(error) => LocalReply {
                    hub_confirmed: Some(false),
                    outcome: format!("the Hub did not confirm: {error}"),
                    ..LocalReply::accepted(&command, "")
                },
            }
        }
        LocalCommand::ResultStatus { .. } => status(core, &command, &record).await,
        LocalCommand::Attach { .. }
        | LocalCommand::Detach { .. }
        | LocalCommand::Link { .. }
        | LocalCommand::Unlink { .. } => core.deliverable_command(&command).await,
    }
}

/// Reconcile the Task Result first, then latch the same graceful Close path a Hub-relayed
/// `ControlOperation::Close` uses for this Worker's claimed execution.
///
/// Close never force-kills an active turn: the driver drains the current Round and the
/// existing closing path settles and finishes. An already closing or terminal Task is
/// idempotent, and a Result sync failure does not prevent the local Close latch (finalization
/// retries the independent Result intent).
async fn done_with_close(
    core: &Arc<RuntimeCore>,
    command: &LocalCommand,
    task_id: &TaskId,
) -> LocalReply {
    let (hub_confirmed, local_sha256, hub_sha256, sync_outcome) =
        match core.sync_result_now(task_id).await {
            Ok(sha) => (
                Some(true),
                sha.clone(),
                sha,
                "the Hub holds the current result".to_owned(),
            ),
            Err(ResultSyncError::Hub(ReportError::StaleWrite(_))) => (
                Some(false),
                None,
                None,
                "the Hub refused this connection token; reconnect and retry".to_owned(),
            ),
            Err(ResultSyncError::NoConnection) => (
                Some(false),
                None,
                None,
                "no live Hub connection; result sync will resume".to_owned(),
            ),
            Err(error) => (
                Some(false),
                None,
                None,
                format!("the Hub did not confirm yet: {error}"),
            ),
        };
    let request_id = format!("local-done-close-{}", protocol::now_ms());
    let request = TaskControlPayload {
        task_id: task_id.clone(),
        request_id,
        operation: ControlOperation::Close,
        message: None,
        after_round: None,
    };
    let answer = core.apply_control(task_id, &request).await;
    let (close_accepted, close_outcome) = match (answer.outcome, answer.reason) {
        (ControlOutcome::Accepted, _) => (true, "close accepted"),
        (ControlOutcome::Unavailable, Some(ControlReason::NoLiveExecution)) => (
            true,
            "close already satisfied (task is already closing or terminal)",
        ),
        (ControlOutcome::Unsupported, reason) => (
            false,
            match reason {
                Some(ControlReason::NotInteractive) => "close unsupported (not interactive)",
                _ => "close unsupported",
            },
        ),
        (ControlOutcome::Unavailable, Some(ControlReason::ControlChannelLost)) => {
            (false, "close unavailable (control channel lost)")
        }
        (ControlOutcome::Unavailable, _) => (false, "close unavailable"),
        (ControlOutcome::Rejected, _) => (false, "close rejected"),
        (ControlOutcome::Uncertain, _) => (false, "close outcome uncertain"),
    };
    let outcome = format!("{sync_outcome}; {close_outcome}");
    let mut reply = LocalReply {
        hub_confirmed,
        local_sha256,
        hub_sha256,
        close_accepted: Some(close_accepted),
        outcome,
        ..LocalReply::accepted(command, "")
    };
    if !close_accepted {
        reply.local_receipt = false;
    }
    reply
}

/// Reconcile one `myrlet progress` request and answer honestly about local handling versus
/// Hub confirmation.
///
/// The request itself is the durable notification: a missing Socket, no live connection, a
/// pending delivery, or a newer file all recover from the next read, so no separate
/// "requested" flag is stored. A missing or invalid file is deferred, leaving any pending
/// intent and the last accepted Hub value untouched.
async fn progress_sync(
    core: &Arc<RuntimeCore>,
    command: &LocalCommand,
    task_id: &TaskId,
) -> LocalReply {
    match core.reconcile_progress(task_id).await {
        ProgressOutcome::Confirmed => LocalReply {
            hub_confirmed: Some(true),
            outcome: "the Hub holds the current progress".into(),
            ..LocalReply::accepted(command, "")
        },
        ProgressOutcome::Unchanged => LocalReply {
            hub_confirmed: Some(true),
            outcome: "the Hub already held this progress".into(),
            ..LocalReply::accepted(command, "")
        },
        ProgressOutcome::Missing => LocalReply {
            hub_confirmed: Some(false),
            outcome: "no progress file to sync; nothing was sent".into(),
            ..LocalReply::accepted(command, "")
        },
        ProgressOutcome::Invalid(reason) => LocalReply {
            hub_confirmed: Some(false),
            outcome: format!("progress file is not valid; nothing was sent: {reason}"),
            ..LocalReply::accepted(command, "")
        },
        ProgressOutcome::Pending => LocalReply {
            hub_confirmed: Some(false),
            outcome: "progress is valid but delivery is pending".into(),
            ..LocalReply::accepted(command, "")
        },
        ProgressOutcome::Disconnected => LocalReply {
            hub_confirmed: Some(false),
            outcome:
                "progress validated and recorded locally; no live Hub connection, sync will resume"
                    .into(),
            ..LocalReply::accepted(command, "")
        },
        ProgressOutcome::Storage(error) => {
            tracing::warn!(task = %task_id, %error, "progress intent could not be persisted");
            LocalReply {
                hub_confirmed: Some(false),
                outcome: format!(
                    "the local Task record could not be saved; nothing was sent: {error}"
                ),
                ..LocalReply::rejected(command, "")
            }
        }
        ProgressOutcome::ConfirmedUnsaved(error) => {
            // The Hub accepted this write, but the Worker could not save the acknowledgement.
            // It cannot claim a durable confirmation it did not record; the intent stays and
            // an identical replay later settles the state.
            tracing::warn!(task = %task_id, %error, "confirmed progress ack was not saved");
            LocalReply {
                hub_confirmed: Some(false),
                outcome: format!(
                    "the Hub accepted this progress, but the local acknowledgement could not \
                     be saved and will replay: {error}"
                ),
                ..LocalReply::accepted(command, "")
            }
        }
        ProgressOutcome::StampExhausted => LocalReply {
            hub_confirmed: Some(false),
            outcome: "the persisted observation stamp cannot advance; nothing was sent".into(),
            ..LocalReply::accepted(command, "")
        },
    }
}

/// Compare the local file with the Hub copy without writing either side.
async fn status(
    core: &Arc<RuntimeCore>,
    command: &LocalCommand,
    record: &LocalTaskRecord,
) -> LocalReply {
    let local = read_result(&record.result_path());
    let local_sha = local_result_text(&local).map(result_sha256);
    let (comparison, hub_sha) = match core.hub_result_sha(&record.task_id).await {
        Ok(hub) => (compare(local_sha.as_deref(), hub.as_deref()), hub),
        Err(_) => (ResultComparison::Unknown, None),
    };
    LocalReply {
        hub_confirmed: None,
        outcome: comparison.as_str().to_string(),
        hub_sha256: hub_sha,
        local_sha256: local_sha,
        ..LocalReply::accepted(command, "")
    }
}

fn compare(local: Option<&str>, hub: Option<&str>) -> ResultComparison {
    match (local, hub) {
        (Some(left), Some(right)) if left == right => ResultComparison::Equal,
        (Some(_), Some(_)) => ResultComparison::Different,
        (Some(_), None) => ResultComparison::MissingRemotely,
        (None, Some(_)) => ResultComparison::MissingLocally,
        (None, None) => ResultComparison::Absent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn control_connection_cap_closes_excess_clients() {
        let directory = tempfile::tempdir().expect("temp dir");
        let socket = directory.path().join("control.sock");
        let listener = UnixListener::bind(&socket).expect("bind control socket");
        let connections = Arc::new(Semaphore::new(1));

        let first = UnixStream::connect(&socket).await.expect("first client");
        let (accepted, permit) = accept_connection(&listener, &connections)
            .await
            .expect("accept first")
            .expect("first connection fits");
        let mut excess = UnixStream::connect(&socket).await.expect("excess client");
        assert!(
            accept_connection(&listener, &connections)
                .await
                .expect("accept excess")
                .is_none(),
            "a full connection budget rejects the accepted socket"
        );
        let mut byte = [0_u8; 1];
        let read = tokio::time::timeout(std::time::Duration::from_secs(1), excess.read(&mut byte))
            .await
            .expect("excess client closes promptly")
            .expect("read excess client");
        assert_eq!(read, 0, "the excess socket is closed immediately");

        drop((accepted, permit));
        let replacement = UnixStream::connect(&socket)
            .await
            .expect("replacement client");
        assert!(
            accept_connection(&listener, &connections)
                .await
                .expect("accept replacement")
                .is_some(),
            "releasing a permit admits a later connection"
        );
        drop((first, replacement));
    }
}
