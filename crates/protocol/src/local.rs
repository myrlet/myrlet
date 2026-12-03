//! Local Worker command channel: the `myrlet` CLI's execution-local operations.
//!
//! A `done <task-id>`, `result check/sync/status <task-id>` call never touches the Hub
//! directly. It writes one line to the Worker's private control socket; the Worker
//! resolves the recorded Task ID and rereads its own files. A Task ID from an old
//! execution therefore cannot affect a newer Task that happens to reuse the same Slot.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::context::{ContextIndex, ContextPage};
use crate::id::TaskId;

/// Bound on one control request, matching the Hub's fixed request timeout.
const LOCAL_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Bound on one control reply line: both claim prompts at their maximum encoded size.
const MAX_LOCAL_REPLY_BYTES: u64 = 256 * 1024;

/// One execution-local request the CLI hands to the running Worker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "operation",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum LocalCommand {
    /// Return the bounded context index captured by this Task's first committed claim.
    ContextShow { task_id: TaskId },
    /// Read effective prompt texts in order, or one named prompt, as one bounded page.
    ContextPromptsRead {
        task_id: TaskId,
        name: Option<String>,
        cursor: Option<String>,
    },
    /// Read one skill file (default SKILL.md) as one bounded page.
    ContextSkillsRead {
        task_id: TaskId,
        name: String,
        path: Option<String>,
        cursor: Option<String>,
    },
    /// The Harness globally rewrote its Progress file: request one reconciliation.
    ProgressSync { task_id: TaskId },
    /// The Harness finished its own work: request Result reconciliation, never termination.
    Done { task_id: TaskId },
    /// Advisory Markdown/format feedback; never blocks sync or Finish.
    ResultCheck { task_id: TaskId },
    /// Request one reconciliation and report its outcome.
    ResultSync { task_id: TaskId },
    /// Compare local and Hub content without writing either side.
    ResultStatus { task_id: TaskId },
}

impl LocalCommand {
    /// The Task this operation is scoped to.
    pub fn task_id(&self) -> &TaskId {
        match self {
            Self::ContextShow { task_id }
            | Self::ContextPromptsRead { task_id, .. }
            | Self::ContextSkillsRead { task_id, .. }
            | Self::ProgressSync { task_id }
            | Self::Done { task_id }
            | Self::ResultCheck { task_id }
            | Self::ResultSync { task_id }
            | Self::ResultStatus { task_id } => task_id,
        }
    }

    /// Stable operation label used in replies and `--json` output.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::ContextShow { .. } => "context_show",
            Self::ContextPromptsRead { .. } => "context_prompts_read",
            Self::ContextSkillsRead { .. } => "context_skills_read",
            Self::ProgressSync { .. } => "progress_sync",
            Self::Done { .. } => "done",
            Self::ResultCheck { .. } => "result_check",
            Self::ResultSync { .. } => "result_sync",
            Self::ResultStatus { .. } => "result_status",
        }
    }
}

/// One local reply. Exit status and `hubConfirmed` are kept separate on purpose so a
/// Harness can tell "the Worker received this" from "the Hub stored this".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    /// Advisory warnings from `result check`; empty for other operations.
    #[serde(default)]
    pub warnings: Vec<String>,
    /// SHA-256 of the Hub content, when the Hub copy is known.
    #[serde(default)]
    pub hub_sha256: Option<String>,
    /// SHA-256 of the local content, when present.
    #[serde(default)]
    pub local_sha256: Option<String>,
    /// Bounded claim-captured context index, present only for context show.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<ContextIndex>,
    /// One paged content read, present only for context prompts/skills read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<ContextPage>,
}

impl LocalReply {
    pub fn accepted(command: &LocalCommand, outcome: impl Into<String>) -> Self {
        Self {
            operation: command.kind().to_string(),
            task_id: command.task_id().to_string(),
            local_receipt: true,
            hub_confirmed: None,
            outcome: outcome.into(),
            warnings: Vec::new(),
            hub_sha256: None,
            local_sha256: None,
            context: None,
            page: None,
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
            warnings: Vec::new(),
            hub_sha256: None,
            local_sha256: None,
            context: None,
            page: None,
        }
    }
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
    max_reply_bytes: u64,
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
    let mut reader = BufReader::new(stream).take(max_reply_bytes);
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_tagged_by_task_id_and_use_canonical_kind_names() {
        let command: LocalCommand = parse_request(r#"{"operation":"done","taskId":"task_1"}"#)
            .expect("task-scoped request");
        assert_eq!(command.task_id(), &TaskId::new("task_1"));
        assert_eq!(command.kind(), "done");
        for operation in [
            "context_show",
            "progress_sync",
            "result_check",
            "result_sync",
            "result_status",
        ] {
            let raw = format!(r#"{{"operation":"{operation}","taskId":"task_1"}}"#);
            let command = parse_request(&raw).unwrap();
            assert_eq!(command.task_id(), &TaskId::new("task_1"));
            assert_eq!(command.kind(), operation);
        }
        assert_eq!(
            serde_json::to_value(LocalCommand::Done {
                task_id: TaskId::new("task_1")
            })
            .unwrap(),
            serde_json::json!({ "operation": "done", "taskId": "task_1" })
        );
        assert!(parse_request(r#"{"operation":"done","unknownField":true}"#).is_err());
    }

    #[test]
    fn replies_name_the_task_and_keep_the_operation_label() {
        let command = LocalCommand::ResultStatus {
            task_id: TaskId::new("task_1"),
        };
        let reply = LocalReply::accepted(&command, "equal");
        assert_eq!(reply.operation, "result_status");
        assert_eq!(reply.task_id, "task_1");
        let value = serde_json::to_value(&reply).unwrap();
        assert_eq!(value["taskId"], "task_1");
        assert_eq!(value["localReceipt"], true);
        let rejected = LocalReply::rejected_unknown("bad");
        assert!(!rejected.local_receipt);
        assert!(rejected.task_id.is_empty());

        let context = LocalReply {
            context: Some(ContextIndex {
                workspace_id: crate::WorkspaceId::new("ops"),
                prompts: Vec::new(),
                skills: Vec::new(),
                truncated: false,
            }),
            ..LocalReply::accepted(&command, "context")
        };
        let value = serde_json::to_value(&context).unwrap();
        assert_eq!(value["context"]["workspaceId"], "ops");
        assert_eq!(value["context"]["prompts"], serde_json::json!([]));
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
                task_id: TaskId::new("task_1"),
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
            stream.write_all(&[b'x'; 256]).expect("write reply");
            stream.write_all(b"\n").expect("write newline");
        });
        let error = send_with(
            &socket,
            &LocalCommand::Done {
                task_id: TaskId::new("task_1"),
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
