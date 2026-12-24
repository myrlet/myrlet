//! Thin per-Task shim: a tiny independent process that owns one interactive Harness's
//! stdin pipe so the Harness keeps running when the Worker process exits.
//!
//! The shim has no business logic, Hub/HTTP client, or SQLite. It spawns the Harness in its
//! own process group with stdout/stderr appended straight to the Task's capture files,
//! retains the Harness `ChildStdin`, and serves a minimal newline-delimited JSON protocol on
//! `shim.sock`. Clients may disconnect and reconnect at any time; disconnecting never closes
//! the Harness stdin. The shim exits only after the Harness exits, after removing its socket.

use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::ChildStdin;

mod server;

pub use server::run_cli;

/// Name of the per-Task shim socket inside `worker/tasks/<taskId>/`.
pub(crate) const SOCKET_NAME: &str = "shim.sock";

/// The Worker executable supports the internal `worker shim` subcommand. Resolve it from the
/// running executable, or locate the built `worker` binary in an ancestor output directory
/// when an integration test harness executes from Cargo's build output.
pub(crate) fn worker_program() -> PathBuf {
    let current = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("worker"));
    if current.file_name().and_then(|name| name.to_str()) == Some("worker") {
        return current;
    }
    for ancestor in current.ancestors().skip(1).take(6) {
        let candidate = ancestor.join("worker");
        if candidate.is_file() {
            return candidate;
        }
    }
    current
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(crate) enum ShimRequest {
    WriteStdin { data: String },
    CloseStdin,
    Cancel,
    Status,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct ShimResponse {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<ShimStatus>,
}

impl ShimResponse {
    fn ok() -> Self {
        Self {
            ok: true,
            error: None,
            status: None,
        }
    }

    fn error(error: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(error.into()),
            status: None,
        }
    }

    fn status(status: ShimStatus) -> Self {
        Self {
            ok: true,
            error: None,
            status: Some(status),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ShimStatus {
    pub alive: bool,
    pub pgid: u32,
    pub execution_ref: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
}

/// Async client for one Task's `shim.sock`. Every operation uses a fresh connection, so a
/// closed connection never implies stdin closure and every call transparently reconnects.
#[derive(Debug, Clone)]
pub(crate) struct ShimClient {
    socket: PathBuf,
}

impl ShimClient {
    pub(crate) fn new(socket: PathBuf) -> Self {
        Self { socket }
    }

    async fn request(&self, request: &ShimRequest) -> io::Result<ShimResponse> {
        let stream = tokio::net::UnixStream::connect(&self.socket).await?;
        let (read, mut write) = stream.into_split();
        let mut encoded = serde_json::to_string(request).map_err(io::Error::other)?;
        encoded.push('\n');
        write.write_all(encoded.as_bytes()).await?;
        write.flush().await?;
        let mut reader = BufReader::new(read);
        let mut line = String::new();
        reader.read_line(&mut line).await?;
        if line.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "shim closed the connection without a reply",
            ));
        }
        serde_json::from_str(&line).map_err(io::Error::other)
    }

    async fn checked(&self, request: &ShimRequest) -> io::Result<()> {
        let response = self.request(request).await?;
        if response.ok {
            Ok(())
        } else {
            Err(io::Error::other(
                response
                    .error
                    .unwrap_or_else(|| "shim rejected request".to_owned()),
            ))
        }
    }

    pub(crate) async fn write_stdin(&self, bytes: &[u8]) -> io::Result<()> {
        let data = std::str::from_utf8(bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        self.checked(&ShimRequest::WriteStdin {
            data: data.to_owned(),
        })
        .await
    }

    pub(crate) async fn close_stdin(&self) -> io::Result<()> {
        self.checked(&ShimRequest::CloseStdin).await
    }

    pub(crate) async fn cancel(&self) -> io::Result<()> {
        self.checked(&ShimRequest::Cancel).await
    }

    /// Query the shim for the live Harness identity and exit code once exited.
    pub(crate) async fn status(&self) -> io::Result<ShimStatus> {
        let response = self.request(&ShimRequest::Status).await?;
        if !response.ok {
            return Err(io::Error::other(
                response
                    .error
                    .unwrap_or_else(|| "shim rejected status request".to_owned()),
            ));
        }
        response.status.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "shim status reply carried no status",
            )
        })
    }
}

/// The control input pipe held by the driver: either the direct child pipe or the Task shim.
#[derive(Debug)]
pub(crate) enum ControlInput {
    Direct(ChildStdin),
    Shim(ShimClient),
}

impl ControlInput {
    pub(crate) async fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self {
            Self::Direct(stdin) => {
                stdin.write_all(bytes).await?;
                stdin.flush().await
            }
            Self::Shim(client) => client.write_stdin(bytes).await,
        }
    }

    pub(crate) async fn close(self) {
        match self {
            Self::Direct(stdin) => drop(stdin),
            Self::Shim(client) => {
                if let Err(error) = client.close_stdin().await {
                    tracing::warn!(%error, "shim close_stdin failed");
                }
            }
        }
    }
}
