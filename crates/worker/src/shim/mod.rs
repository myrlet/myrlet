//! Thin per-Task shim: a tiny independent process that owns one interactive Harness's
//! stdin pipe so the Harness keeps running when the Worker process exits.
//!
//! The shim has no business logic, Hub/HTTP client, or SQLite. It spawns the Harness in its
//! own process group with stdout/stderr appended straight to the Task's capture files,
//! retains the Harness `ChildStdin`, and serves a minimal newline-delimited JSON protocol on
//! `shim.sock`. Clients may disconnect and reconnect at any time; disconnecting never closes
//! the Harness stdin. The shim exits only after the Harness exits, after removing its socket.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::process::ChildStdin;

mod frame;
mod server;

pub(crate) use frame::read_response;

pub use server::run_cli;

/// Name of the per-Task shim socket inside `worker/tasks/<taskId>/`.
pub(crate) const SOCKET_NAME: &str = "shim.sock";

/// The standalone shim binary name.
const MYRLET_SHIM: &str = "myrlet-shim";
/// The Worker executable name.
const WORKER_PROGRAM: &str = "worker";

/// How the Worker launches the per-Task shim. A standalone `myrlet-shim` keeps the running
/// shim's on-disk executable unchanged across Worker upgrades (preserving macOS Local
/// Network permission); the `worker shim` subcommand remains the fallback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShimProgram {
    /// Standalone `myrlet-shim` executable invoked directly with shim arguments.
    Binary(PathBuf),
    /// Backward-compatible `worker shim` subcommand on the Worker executable.
    WorkerSubcommand(PathBuf),
}

impl ShimProgram {
    /// Resolve the shim executable for this process: a sibling `myrlet-shim` first, then one
    /// on `PATH`, then the Worker's own `shim` subcommand.
    pub fn for_current_process() -> Self {
        let current = std::env::current_exe().unwrap_or_else(|_| PathBuf::from(WORKER_PROGRAM));
        Self::resolve(&current, std::env::var_os("PATH").as_deref())
    }

    fn resolve(current: &Path, path: Option<&OsStr>) -> Self {
        let worker = worker_program_from(current);
        if let Some(sibling) = worker.parent().and_then(shim_in_directory) {
            return Self::Binary(sibling);
        }
        if let Some(found) = path.and_then(find_on_path) {
            return Self::Binary(found);
        }
        Self::WorkerSubcommand(worker)
    }

    pub(crate) fn program(&self) -> &Path {
        match self {
            Self::Binary(program) | Self::WorkerSubcommand(program) => program,
        }
    }

    pub(crate) fn uses_worker_subcommand(&self) -> bool {
        matches!(self, Self::WorkerSubcommand(_))
    }
}

/// Resolve the shim program for the current Worker process.
pub(crate) fn shim_program() -> ShimProgram {
    ShimProgram::for_current_process()
}

/// Locate the built `worker` binary from the running executable, or from an ancestor output
/// directory when an integration test harness executes from Cargo's build output.
fn worker_program_from(current: &Path) -> PathBuf {
    if current.file_name().and_then(|name| name.to_str()) == Some(WORKER_PROGRAM) {
        return current.to_path_buf();
    }
    for ancestor in current.ancestors().skip(1).take(6) {
        let candidate = ancestor.join(WORKER_PROGRAM);
        if candidate.is_file() {
            return candidate;
        }
    }
    current.to_path_buf()
}

fn shim_in_directory(directory: &Path) -> Option<PathBuf> {
    // An empty PATH segment or missing current_exe parent means the current directory;
    // never resolve a relative `./myrlet-shim` from there.
    if directory.as_os_str().is_empty() {
        return None;
    }
    let candidate = directory.join(MYRLET_SHIM);
    is_executable_file(&candidate).then_some(candidate)
}

fn find_on_path(path: &OsStr) -> Option<PathBuf> {
    std::env::split_paths(path).find_map(|directory| shim_in_directory(&directory))
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: `c_path` is a valid NUL-terminated path and `access` only reads it.
        unsafe { libc::access(c_path.as_ptr(), libc::X_OK) == 0 }
    }
    #[cfg(not(unix))]
    {
        true
    }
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
        read_response(read).await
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
        // A stalled peer must not prevent the driver from arming CloseGrace.
        tokio::time::timeout(
            crate::harness::state::RESPONSE_BOUND,
            self.checked(&ShimRequest::CloseStdin),
        )
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "shim close_stdin timed out"))?
    }

    pub(crate) async fn cancel(&self) -> io::Result<()> {
        self.checked(&ShimRequest::Cancel).await
    }

    /// Query the shim for the live Harness identity and exit code once exited.
    pub(crate) async fn status(&self) -> io::Result<ShimStatus> {
        // Recovery runs before the Worker connects. A wedged or older shim must not
        // prevent the remaining Tasks from being recovered. Allow an in-flight cancel.
        let response = tokio::time::timeout(
            crate::process_group::CANCEL_ACK_BOUND,
            self.request(&ShimRequest::Status),
        )
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "shim status timed out"))??;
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

#[cfg(test)]
mod tests {
    use super::{ShimProgram, MYRLET_SHIM, WORKER_PROGRAM};
    use std::path::Path;

    #[tokio::test]
    async fn stalled_close_reply_after_successful_status_has_a_deadline() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("shim.sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let client = super::ShimClient::new(socket);
        let server = async {
            let mut status = BufReader::new(listener.accept().await.unwrap().0);
            let mut line = String::new();
            status.read_line(&mut line).await.unwrap();
            assert!(line.contains("status"));
            status.get_mut().write_all(b"{\"ok\":true,\"status\":{\"alive\":true,\"pgid\":1,\"executionRef\":\"fixture\"}}\n").await.unwrap();
            let mut close = BufReader::new(listener.accept().await.unwrap().0);
            line.clear();
            close.read_line(&mut line).await.unwrap();
            assert!(line.contains("close_stdin"));
            // The client must give up and disconnect without any response.
            assert_eq!(close.read_line(&mut line).await.unwrap(), 0);
        };
        let calls = async {
            assert!(client.status().await.unwrap().alive);
            let error = client.close_stdin().await.unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        };
        let bound = crate::harness::state::RESPONSE_BOUND + std::time::Duration::from_secs(2);
        tokio::time::timeout(bound, async { tokio::join!(server, calls) })
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn unresponsive_status_probe_has_a_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("shim.sock");
        // The kernel accepts the connection, but the shim never reads or replies.
        let _listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let client = super::ShimClient::new(socket);
        let result = tokio::time::timeout(
            crate::process_group::CANCEL_ACK_BOUND + std::time::Duration::from_secs(2),
            client.status(),
        )
        .await
        .expect("an unresponsive shim cannot block Worker restart");
        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
    }

    fn executable(path: &Path) {
        std::fs::write(path, b"#!/bin/sh\n").expect("write executable");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
                .expect("chmod executable");
        }
    }

    #[test]
    fn resolves_sibling_myrlet_shim_before_path_and_worker_subcommand_fallback() {
        let directory = tempfile::tempdir().expect("temp dir");
        let worker = directory.path().join(WORKER_PROGRAM);
        executable(&worker);
        let shim = directory.path().join(MYRLET_SHIM);
        executable(&shim);

        let path_directory = tempfile::tempdir().expect("path dir");
        let path_shim = path_directory.path().join(MYRLET_SHIM);
        executable(&path_shim);

        assert_eq!(
            ShimProgram::resolve(&worker, Some(path_directory.path().as_os_str())),
            ShimProgram::Binary(shim.clone())
        );

        std::fs::remove_file(&shim).expect("remove sibling shim");
        assert_eq!(
            ShimProgram::resolve(&worker, Some(path_directory.path().as_os_str())),
            ShimProgram::Binary(path_shim)
        );

        let empty_path = tempfile::tempdir().expect("empty path dir");
        assert_eq!(
            ShimProgram::resolve(&worker, Some(empty_path.path().as_os_str())),
            ShimProgram::WorkerSubcommand(worker)
        );
    }

    #[test]
    fn resolves_sibling_myrlet_shim_next_to_built_worker_from_test_harness() {
        let directory = tempfile::tempdir().expect("temp dir");
        let debug = directory.path().join("target").join("debug");
        std::fs::create_dir_all(&debug).expect("debug dir");
        let worker = debug.join(WORKER_PROGRAM);
        let shim = debug.join(MYRLET_SHIM);
        executable(&worker);
        executable(&shim);
        let harness = debug.join("deps").join("runtime-test-binary");
        std::fs::create_dir_all(harness.parent().unwrap()).expect("deps dir");
        std::fs::write(&harness, b"").expect("write harness placeholder");

        assert_eq!(
            ShimProgram::resolve(&harness, None),
            ShimProgram::Binary(shim)
        );
    }

    #[test]
    fn ignores_non_executable_myrlet_shim_files() {
        let directory = tempfile::tempdir().expect("temp dir");
        let worker = directory.path().join(WORKER_PROGRAM);
        let shim = directory.path().join(MYRLET_SHIM);
        executable(&worker);
        std::fs::write(&shim, b"not executable").expect("write non-executable shim");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o644))
                .expect("chmod non-executable");
        }
        assert_eq!(
            ShimProgram::resolve(&worker, None),
            ShimProgram::WorkerSubcommand(worker.clone())
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Root may execute a file carrying only another execute bit; this regression
            // targets the ordinary non-root Worker identity.
            // SAFETY: `geteuid` only reads the current process effective UID.
            if unsafe { libc::geteuid() } != 0 {
                std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o001))
                    .expect("chmod other-executable only");
                assert_eq!(
                    ShimProgram::resolve(&worker, None),
                    ShimProgram::WorkerSubcommand(worker.clone())
                );

                let path_directory = tempfile::tempdir().expect("path dir");
                let path_shim = path_directory.path().join(MYRLET_SHIM);
                executable(&path_shim);
                assert_eq!(
                    ShimProgram::resolve(&worker, Some(path_directory.path().as_os_str())),
                    ShimProgram::Binary(path_shim)
                );
            }
        }
    }

    #[test]
    fn skips_empty_directory_segments_when_resolving_myrlet_shim() {
        let empty = Path::new("");
        assert_eq!(super::shim_in_directory(empty), None);

        let path_directory = tempfile::tempdir().expect("path dir");
        let path_shim = path_directory.path().join(MYRLET_SHIM);
        executable(&path_shim);
        let path = std::env::join_paths([empty, path_directory.path()]).expect("join PATH");
        assert_eq!(
            ShimProgram::resolve(Path::new(WORKER_PROGRAM), Some(path.as_os_str()),),
            ShimProgram::Binary(path_shim)
        );
    }
    #[tokio::test]
    async fn truncated_shim_reply_is_not_an_acknowledgement() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("shim.sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let client = super::ShimClient::new(socket);
        let server = async {
            let mut stream = BufReader::new(listener.accept().await.unwrap().0);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            stream.get_mut().write_all(br#"{"ok":true}"#).await.unwrap();
        };
        let (_, result) = tokio::join!(server, client.write_stdin(b"{}\n"));
        assert_eq!(
            result.unwrap_err().kind(),
            std::io::ErrorKind::UnexpectedEof
        );
    }
}
