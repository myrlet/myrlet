//! Owner-only Unix-socket control channel for `myrlet done` and `myrlet result ...`.
//!
//! The CLI never talks to the Hub for execution-local operations. Each request names one
//! Task ID; the Worker resolves its own recorded paths, rereads local content, and decides
//! what to reconcile. A request for a Task this Worker never registered is rejected, so a
//! late or duplicate command cannot touch a newer Task.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use myrlet_protocol::{
    context_index_reply, context_page_reply, encode_reply, result_sha256, LocalCommand, LocalReply,
    ResultComparison, TaskId,
};
use myrlet_worker::{read_result, LocalResult, LocalTaskRecord};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

use super::progress::ProgressOutcome;
use super::{RuntimeCore, RuntimeError};
use crate::reporting::ReportError;

/// One control request is a single small JSON line naming a Task ID. Bound the line so a
/// local client cannot make the Worker buffer an unbounded request.
const MAX_CONTROL_REQUEST_BYTES: usize = 8 * 1024;

/// Bind and protect the private control socket.
///
/// A bind or permission failure is returned to the runtime, which stops the Worker instead
/// of serving a control socket whose owner-only protection was never established. Binding is
/// separate from serving so the daemon can refuse startup on a bad socket without ever
/// exposing the normal local channel before its first authenticated Hub session.
pub(super) fn bind(socket_path: &Path) -> Result<UnixListener, RuntimeError> {
    let _ = std::fs::remove_file(socket_path);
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
        let _ = std::fs::remove_file(socket_path);
        return Err(RuntimeError::ControlSocket {
            path: socket_path.to_path_buf(),
            source,
        });
    }
    Ok(listener)
}

/// Serve already-bound control requests until the process exits.
pub(super) async fn serve(core: Arc<RuntimeCore>, listener: UnixListener) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let core = Arc::clone(&core);
                tokio::spawn(async move { handle(core, stream).await });
            }
            Err(error) => tracing::debug!(%error, "control connection failed"),
        }
    }
}

/// Serve one CLI request under the shared request bound and write one JSON reply line.
async fn handle(core: Arc<RuntimeCore>, stream: UnixStream) {
    match tokio::time::timeout(crate::tls::HTTP_TIMEOUT, handle_request(core, stream)).await {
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
        Ok(_) => match myrlet_protocol::parse_request(&line) {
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
            serde_json::to_vec(&fallback).expect("a rejected reply always encodes as JSON")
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
    let Some(record) = core.store.get(&task_id) else {
        return LocalReply::rejected(
            &command,
            "no locally recorded Task has this ID on this Worker",
        );
    };
    match command {
        LocalCommand::ContextShow { .. } => match record.claim_context_snapshot.as_ref() {
            Some(snapshot) => context_index_reply(&command, snapshot)
                .unwrap_or_else(|error| LocalReply::rejected(&command, error)),
            None => {
                LocalReply::rejected(&command, "this Task has no claim-captured context snapshot")
            }
        },
        LocalCommand::ContextPromptsRead {
            ref name,
            ref cursor,
            ..
        } => match record.claim_context_snapshot.as_ref() {
            Some(snapshot) => match snapshot.prompts_text(name.as_deref()) {
                Some(text) => context_page_reply(
                    &command,
                    "prompts",
                    name.clone(),
                    None,
                    &text,
                    cursor.as_deref(),
                )
                .unwrap_or_else(|error| LocalReply::rejected(&command, error)),
                None => LocalReply::rejected(&command, "no effective prompt has that name"),
            },
            None => {
                LocalReply::rejected(&command, "this Task has no claim-captured context snapshot")
            }
        },
        LocalCommand::ContextSkillsRead {
            ref name,
            ref path,
            ref cursor,
            ..
        } => match record.claim_context_snapshot.as_ref() {
            Some(snapshot) => match snapshot.skill_text(name, path.as_deref()) {
                Some(text) => context_page_reply(
                    &command,
                    "skill",
                    Some(name.clone()),
                    Some(path.clone().unwrap_or_else(|| "SKILL.md".to_string())),
                    &text,
                    cursor.as_deref(),
                )
                .unwrap_or_else(|error| LocalReply::rejected(&command, error)),
                None => LocalReply::rejected(
                    &command,
                    "the selected skill or relative file is not in this Task's snapshot",
                ),
            },
            None => {
                LocalReply::rejected(&command, "this Task has no claim-captured context snapshot")
            }
        },
        LocalCommand::ProgressSync { .. } => progress_sync(core, &command, &task_id).await,
        LocalCommand::Done { .. } => {
            if core.session.connection_id().is_none() {
                return LocalReply::rejected(&command, "no live Hub connection; sync will resume");
            }
            // `done` requests reconciliation; it never authorizes Finish, which remains
            // the Worker's own observation of the Harness process ending.
            match core.sync_result_now(&task_id).await {
                Ok(sha) => LocalReply {
                    hub_confirmed: Some(true),
                    local_sha256: sha.clone(),
                    hub_sha256: sha,
                    outcome: "recorded that handling ended; the Hub holds the current result"
                        .into(),
                    ..LocalReply::accepted(&command, "")
                },
                Err(ReportError::StaleWrite(_)) => LocalReply::rejected(
                    &command,
                    "the Hub refused this connection token; reconnect and retry",
                ),
                Err(error) => LocalReply {
                    hub_confirmed: Some(false),
                    outcome: format!("handling recorded; the Hub did not confirm yet: {error}"),
                    ..LocalReply::accepted(&command, "")
                },
            }
        }
        LocalCommand::ResultCheck { .. } => {
            let local = read_result(&record.result_path());
            let warnings = check_markdown(&local);
            LocalReply {
                local_sha256: local_text(&local).map(result_sha256),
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
                Err(ReportError::StaleWrite(_)) => LocalReply::rejected(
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
        LocalCommand::DeliverableArtifactAdd { .. }
        | LocalCommand::DeliverableArtifactRemove { .. }
        | LocalCommand::DeliverableLinkAdd { .. }
        | LocalCommand::DeliverableLinkRemove { .. } => core.deliverable_command(&command).await,
    }
}

/// Reconcile one `progress sync` request and answer honestly about local handling versus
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
    let local_sha = local_text(&local).map(result_sha256);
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

fn local_text(local: &LocalResult) -> Option<&str> {
    match local {
        LocalResult::Content(text) => Some(text),
        _ => None,
    }
}

/// Advisory Markdown feedback: never fatal, never blocks sync or Finish.
fn check_markdown(local: &LocalResult) -> Vec<String> {
    match local {
        LocalResult::Unreadable => {
            vec!["the result file could not be read safely; the Hub copy is preserved".into()]
        }
        LocalResult::Absent | LocalResult::Empty => Vec::new(),
        LocalResult::Content(text) => {
            let mut warnings = Vec::new();
            if !text.starts_with('#') {
                warnings.push("the result does not start with a Markdown heading".into());
            }
            if text.lines().count() > 5_000 {
                warnings.push("the result is unusually long (over 5000 lines)".into());
            }
            warnings
        }
    }
}
