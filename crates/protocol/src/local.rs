//! Local Worker command channel: the `myrlet` CLI's execution-local operations.
//!
//! A `context`, `progress`, `done`, or `result <task-id>` call never touches the Hub
//! directly. It writes one line to the Worker's private control socket; the Worker
//! resolves the recorded Task ID and rereads its own files. A Task ID from an old
//! execution therefore cannot affect a newer Task that happens to reuse the same Slot.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::context::TaskContext;
use crate::id::TaskId;

/// Bound on one control request, matching the Hub's fixed request timeout.
const LOCAL_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Bound on one serialized control reply line.
pub const MAX_LOCAL_REPLY_BYTES: usize = 256 * 1024;

/// One execution-local request the CLI hands to the running Worker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "operation",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum LocalCommand {
    /// Return the complete Context captured by this Task's first committed claim.
    Context { task_id: TaskId },
    /// The Harness globally rewrote its Progress file: request one reconciliation.
    Progress { task_id: TaskId },
    /// The Harness finished its own work: request Result reconciliation, and with `close`
    /// also latch graceful Close for this Worker's claimed execution.
    Done {
        task_id: TaskId,
        #[serde(default)]
        close: bool,
    },
    /// Advisory Markdown/format feedback; never blocks sync or Finish.
    ResultCheck { task_id: TaskId },
    /// Request one reconciliation and report its outcome.
    ResultSync { task_id: TaskId },
    /// Compare local and Hub content without writing either side.
    ResultStatus { task_id: TaskId },
    /// Explicitly register one local file as an Artifact of this Task.
    Attach { task_id: TaskId, path: String },
    /// Remove a pending or confirmed Artifact from this Task's Deliverable.
    Detach {
        task_id: TaskId,
        artifact_id: String,
    },
    /// Register one external URL as a Link of this Task's Deliverable.
    Link {
        task_id: TaskId,
        url: String,
        title: Option<String>,
    },
    /// Remove one Link from this Task's Deliverable.
    Unlink { task_id: TaskId, link_id: String },
}

impl LocalCommand {
    /// The Task this operation is scoped to.
    pub fn task_id(&self) -> &TaskId {
        match self {
            Self::Context { task_id }
            | Self::Progress { task_id }
            | Self::Done { task_id, .. }
            | Self::ResultCheck { task_id }
            | Self::ResultSync { task_id }
            | Self::ResultStatus { task_id }
            | Self::Attach { task_id, .. }
            | Self::Detach { task_id, .. }
            | Self::Link { task_id, .. }
            | Self::Unlink { task_id, .. } => task_id,
        }
    }

    /// Stable operation label used in replies and `--json` output.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Context { .. } => "context",
            Self::Progress { .. } => "progress",
            Self::Done { .. } => "done",
            Self::ResultCheck { .. } => "result_check",
            Self::ResultSync { .. } => "result_sync",
            Self::ResultStatus { .. } => "result_status",
            Self::Attach { .. } => "attach",
            Self::Detach { .. } => "detach",
            Self::Link { .. } => "link",
            Self::Unlink { .. } => "unlink",
        }
    }
}

/// Stable result of one explicitly registered Deliverable operation.
///
/// `Pending` is retryable; `Rejected` means the Hub permanently refused the operation and
/// the Worker discarded the local intent. It is carried only by Deliverable commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliverableOutcome {
    Confirmed,
    Pending,
    Rejected,
}

/// One local reply. Exit status and `hubConfirmed` are kept separate on purpose so a
/// Harness can tell "the Worker received this" from "the Hub stored this".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalReply {
    pub operation: String,
    pub task_id: String,
    /// The Worker accepted and acted on the command.
    pub local_receipt: bool,
    /// The Hub confirmed the resulting value, when a Hub write was involved.
    pub hub_confirmed: Option<bool>,
    /// Human summary; for `result status` this names the comparison.
    pub outcome: String,
    /// Precise Deliverable operation outcome; present only for Deliverable commands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deliverable_outcome: Option<DeliverableOutcome>,
    /// Advisory warnings from `result check`; empty for other operations.
    #[serde(default)]
    pub warnings: Vec<String>,
    /// SHA-256 of the Hub content, when the Hub copy is known.
    #[serde(default)]
    pub hub_sha256: Option<String>,
    /// SHA-256 of the local content, when present.
    #[serde(default)]
    pub local_sha256: Option<String>,
    /// Opaque Artifact ID created or addressed by a Deliverable Artifact operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_id: Option<String>,
    /// Opaque Link ID created or addressed by a Deliverable Link operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_id: Option<String>,
    /// The complete claim-captured Context, present only for `context`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Box<TaskContext>>,
    /// Whether `done --close` accepted or already satisfied graceful Close; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_accepted: Option<bool>,
}

impl LocalReply {
    pub fn accepted(command: &LocalCommand, outcome: impl Into<String>) -> Self {
        Self {
            operation: command.kind().to_string(),
            task_id: command.task_id().to_string(),
            local_receipt: true,
            hub_confirmed: None,
            outcome: outcome.into(),
            deliverable_outcome: None,
            warnings: Vec::new(),
            hub_sha256: None,
            local_sha256: None,
            artifact_id: None,
            link_id: None,
            context: None,
            close_accepted: None,
        }
    }

    pub fn rejected(command: &LocalCommand, outcome: impl Into<String>) -> Self {
        Self {
            local_receipt: false,
            ..Self::accepted(command, outcome)
        }
    }

    /// A rejected reply for a request that could not even be decoded.
    pub fn rejected_unknown(outcome: impl Into<String>) -> Self {
        Self {
            operation: "unknown".to_string(),
            task_id: String::new(),
            local_receipt: false,
            hub_confirmed: None,
            outcome: outcome.into(),
            deliverable_outcome: None,
            warnings: Vec::new(),
            hub_sha256: None,
            local_sha256: None,
            artifact_id: None,
            link_id: None,
            context: None,
            close_accepted: None,
        }
    }
}

/// Serialize one control reply, rejecting the complete line when it exceeds the bound.
pub fn encode_reply(reply: &LocalReply) -> Result<Vec<u8>, LocalChannelError> {
    let bytes = serde_json::to_vec(reply).map_err(LocalChannelError::Encode)?;
    if bytes.len() > MAX_LOCAL_REPLY_BYTES {
        return Err(LocalChannelError::ReplyTooLarge {
            size: bytes.len(),
            limit: MAX_LOCAL_REPLY_BYTES,
        });
    }
    Ok(bytes)
}

/// Effective status of the Worker-local result compare performed by `result status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultComparison {
    /// Local and Hub bytes are identical.
    Equal,
    /// Both sides have content, and it differs.
    Different,
    /// The Worker has content and the Hub has none.
    MissingRemotely,
    /// The Hub has content and the Worker has none.
    MissingLocally,
    /// Neither side has any content.
    Absent,
    /// The Hub could not be reached; nothing was compared.
    Unknown,
}

impl ResultComparison {
    /// Canonical `outcome` token for `result status`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Equal => "equal",
            Self::Different => "different",
            Self::MissingRemotely => "missing_remotely",
            Self::MissingLocally => "missing_locally",
            Self::Absent => "absent",
            Self::Unknown => "unknown",
        }
    }
}

/// Send one command to the running Worker and read its reply.
pub fn send(socket: &Path, command: &LocalCommand) -> Result<LocalReply, LocalChannelError> {
    send_with(
        socket,
        command,
        LOCAL_REQUEST_TIMEOUT,
        MAX_LOCAL_REPLY_BYTES,
    )
}

fn send_with(
    socket: &Path,
    command: &LocalCommand,
    timeout: Duration,
    max_reply_bytes: usize,
) -> Result<LocalReply, LocalChannelError> {
    let mut stream = UnixStream::connect(socket).map_err(|source| LocalChannelError::Connect {
        path: socket.to_path_buf(),
        source,
    })?;
    stream
        .set_read_timeout(Some(timeout))
        .and_then(|()| stream.set_write_timeout(Some(timeout)))
        .map_err(|source| LocalChannelError::Io {
            path: socket.to_path_buf(),
            source,
        })?;
    let line = serde_json::to_string(command).map_err(LocalChannelError::Encode)?;
    stream
        .write_all(format!("{line}\n").as_bytes())
        .map_err(|source| LocalChannelError::Io {
            path: socket.to_path_buf(),
            source,
        })?;
    let mut reader = BufReader::new(stream).take(max_reply_bytes as u64);
    let mut reply = String::new();
    reader
        .read_line(&mut reply)
        .map_err(|source| LocalChannelError::Io {
            path: socket.to_path_buf(),
            source,
        })?;
    serde_json::from_str(reply.trim()).map_err(LocalChannelError::Decode)
}

/// Parse one request line received by the Worker's control socket.
pub fn parse_request(line: &str) -> Result<LocalCommand, LocalChannelError> {
    serde_json::from_str(line.trim()).map_err(LocalChannelError::Decode)
}

/// Local control-channel failures.
#[derive(Debug, thiserror::Error)]
pub enum LocalChannelError {
    #[error("no running Worker control channel at {path:?}: {source}")]
    Connect {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("control channel I/O failed at {path:?}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("control request could not be encoded")]
    Encode(#[source] serde_json::Error),
    #[error("control reply was not a valid local reply")]
    Decode(#[source] serde_json::Error),
    #[error("control reply is {size} bytes, exceeding the {limit}-byte limit")]
    ReplyTooLarge { size: usize, limit: usize },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_tagged_by_task_id_and_use_canonical_kind_names() {
        let command: LocalCommand =
            parse_request(r#"{"operation":"done","taskId":"ABCDEFGHJKMNPQRS"}"#)
                .expect("task-scoped request");
        assert_eq!(command.task_id(), &TaskId::new("ABCDEFGHJKMNPQRS").unwrap());
        assert_eq!(command.kind(), "done");
        assert!(matches!(command, LocalCommand::Done { close: false, .. }));
        let closing: LocalCommand =
            parse_request(r#"{"operation":"done","taskId":"ABCDEFGHJKMNPQRS","close":true}"#)
                .expect("done --close request");
        assert!(matches!(closing, LocalCommand::Done { close: true, .. }));
        for operation in [
            "context",
            "progress",
            "result_check",
            "result_sync",
            "result_status",
        ] {
            let raw = format!(r#"{{"operation":"{operation}","taskId":"ABCDEFGHJKMNPQRS"}}"#);
            let command = parse_request(&raw).unwrap();
            assert_eq!(command.task_id(), &TaskId::new("ABCDEFGHJKMNPQRS").unwrap());
            assert_eq!(command.kind(), operation);
        }
        let attach =
            parse_request(r#"{"operation":"attach","taskId":"ABCDEFGHJKMNPQRS","path":"/a"}"#)
                .expect("attach");
        assert_eq!(attach.kind(), "attach");
        assert_eq!(
            serde_json::to_value(LocalCommand::Done {
                task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
                close: false,
            })
            .unwrap(),
            serde_json::json!({
                "operation": "done",
                "taskId": "ABCDEFGHJKMNPQRS",
                "close": false
            })
        );
        assert!(parse_request(r#"{"operation":"done","unknownField":true}"#).is_err());
        for removed in ["context_show", "context_prompts_read", "progress_sync"] {
            let raw = format!(r#"{{"operation":"{removed}","taskId":"ABCDEFGHJKMNPQRS"}}"#);
            assert!(parse_request(&raw).is_err(), "{removed}");
        }
    }

    #[test]
    fn replies_name_the_task_and_keep_the_operation_label() {
        let command = LocalCommand::ResultStatus {
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
        };
        let reply = LocalReply::accepted(&command, "equal");
        assert_eq!(reply.operation, "result_status");
        assert_eq!(reply.task_id, "ABCDEFGHJKMNPQRS");
        let value = serde_json::to_value(&reply).unwrap();
        assert_eq!(value["taskId"], "ABCDEFGHJKMNPQRS");
        assert_eq!(value["localReceipt"], true);
        assert!(value.get("context").is_none());
        let rejected = LocalReply::rejected_unknown("bad");
        assert!(!rejected.local_receipt);
        assert!(rejected.task_id.is_empty());
    }

    #[test]
    fn encode_reply_rejects_an_oversized_complete_reply() {
        let command = LocalCommand::Done {
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            close: false,
        };
        let reply = LocalReply {
            outcome: "x".repeat(MAX_LOCAL_REPLY_BYTES),
            ..LocalReply::accepted(&command, "")
        };
        assert!(matches!(
            encode_reply(&reply),
            Err(LocalChannelError::ReplyTooLarge { size, limit })
                if size > limit && limit == MAX_LOCAL_REPLY_BYTES
        ));
    }

    #[cfg(unix)]
    fn test_socket() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("control.sock");
        (dir, path)
    }

    #[test]
    #[cfg(unix)]
    fn send_times_out_when_the_worker_never_replies() {
        use std::os::unix::net::UnixListener;

        let (_dir, socket) = test_socket();
        let listener = UnixListener::bind(&socket).expect("bind");
        let server = std::thread::spawn(move || {
            let (_stream, _) = listener.accept().expect("accept");
            std::thread::sleep(Duration::from_millis(200));
        });
        let error = send_with(
            &socket,
            &LocalCommand::Done {
                task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
                close: false,
            },
            Duration::from_millis(25),
            MAX_LOCAL_REPLY_BYTES,
        )
        .expect_err("a stalled Worker must not block forever");
        assert!(matches!(
            error,
            LocalChannelError::Io { source, .. }
                if matches!(source.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)
        ));
        server.join().expect("server thread");
    }

    #[test]
    #[cfg(unix)]
    fn send_rejects_an_oversized_reply_line() {
        use std::os::unix::net::UnixListener;

        let (_dir, socket) = test_socket();
        let listener = UnixListener::bind(&socket).expect("bind");
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut request = String::new();
            BufReader::new(stream.try_clone().expect("clone"))
                .read_line(&mut request)
                .expect("read request");
            // The client rejects the oversized line and may close before this
            // fixture finishes writing; the resulting BrokenPipe is expected.
            let _ = stream.write_all(&[b'x'; 256]);
            let _ = stream.write_all(b"\n");
        });
        let error = send_with(
            &socket,
            &LocalCommand::Done {
                task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
                close: false,
            },
            Duration::from_secs(1),
            32,
        )
        .expect_err("a reply longer than the cap must not decode");
        assert!(matches!(error, LocalChannelError::Decode(_)));
        server.join().expect("server thread");
    }

    #[test]
    fn result_comparison_uses_the_documented_outcome_tokens() {
        for (comparison, token) in [
            (ResultComparison::Equal, "equal"),
            (ResultComparison::Different, "different"),
            (ResultComparison::MissingRemotely, "missing_remotely"),
            (ResultComparison::MissingLocally, "missing_locally"),
            (ResultComparison::Absent, "absent"),
            (ResultComparison::Unknown, "unknown"),
        ] {
            assert_eq!(comparison.as_str(), token);
        }
    }
}
