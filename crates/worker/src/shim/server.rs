//! `worker shim` subcommand: spawn one Harness, hold its stdin, and serve `shim.sock`.

use std::io::Write;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::PathBuf;
use std::process::{ExitCode, Stdio};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{mpsc, OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;

use super::frame::{read_line, REQUEST_LIMIT};
use super::{ShimRequest, ShimResponse, ShimStatus};
use crate::adapter::runner::open_append;
use crate::process_group::{
    group_alive, group_has_other_members, leader_exited, terminate_pinned_group,
    terminate_process_group, ProcessIdentity, Termination, CANCEL_ACK_BOUND, CANCEL_GRACE,
    GROUP_SETTLE, TERMINATION_BOUND,
};

const POLL: Duration = Duration::from_millis(25);
const ORPHAN_GRACE: Duration = Duration::from_secs(2);
const CLIENT_READ_BOUND: Duration = Duration::from_secs(5);
const CLIENT_WRITE_BOUND: Duration = Duration::from_secs(1);
const CLIENT_QUEUE: usize = 16;
/// Bound concurrent client sockets so each shim holds a fixed number of connection tasks.
const MAX_CLIENT_CONNECTIONS: usize = 16;
const MALFORMED_REQUEST: &str = "malformed shim request";
const CANCEL_UNCONFIRMED: &str = "cancel did not confirm termination of the Harness group";

const _: () = assert!(
    TERMINATION_BOUND.as_millis() + CLIENT_WRITE_BOUND.as_millis() <= CANCEL_ACK_BOUND.as_millis()
);

struct Config {
    socket: PathBuf,
    stdout: PathBuf,
    stderr: PathBuf,
    cwd: PathBuf,
    program: PathBuf,
    args: Vec<String>,
}

impl Config {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut socket = None;
        let mut stdout = None;
        let mut stderr = None;
        let mut cwd = None;
        let mut index = 0;
        while index < args.len() {
            let flag = args[index].as_str();
            if flag == "--" {
                index += 1;
                break;
            }
            let mut value = || -> Result<PathBuf, String> {
                index += 1;
                args.get(index)
                    .map(PathBuf::from)
                    .ok_or_else(|| format!("missing value for {flag}"))
            };
            match flag {
                "--socket" => socket = Some(value()?),
                "--stdout" => stdout = Some(value()?),
                "--stderr" => stderr = Some(value()?),
                "--cwd" => cwd = Some(value()?),
                other => return Err(format!("unknown shim argument {other:?}")),
            }
            index += 1;
        }
        let program = args
            .get(index)
            .map(PathBuf::from)
            .ok_or_else(|| "missing program after `--`".to_owned())?;
        Ok(Self {
            socket: socket.ok_or_else(|| "missing --socket".to_owned())?,
            stdout: stdout.ok_or_else(|| "missing --stdout".to_owned())?,
            stderr: stderr.ok_or_else(|| "missing --stderr".to_owned())?,
            cwd: cwd.ok_or_else(|| "missing --cwd".to_owned())?,
            program,
            args: args[index + 1..].to_vec(),
        })
    }
}

/// Parse the internal `shim` arguments, detach from the Worker's session, and run until the
/// Harness exits. The exit code mirrors the Harness exit status (nonzero when forced orphan
/// cleanup was required).
pub fn run_cli(args: &[String]) -> Result<ExitCode, String> {
    let config = Config::parse(args)?;
    // SAFETY: `setsid` has no memory preconditions and is called before the runtime threads
    // exist. The Worker launches the shim without putting it in a new process group, so it
    // is not already a process-group leader.
    if unsafe { libc::setsid() } == -1 {
        return Err(format!(
            "shim setsid failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    let code = runtime.block_on(run(config)).inspect_err(|message| {
        // `run` returns Err only before a Harness exists. After spawn, never send a
        // negative ready reply: the Worker relies on it as proof of definite no-launch.
        if let Err(error) = write_ready(&ShimResponse::error(message)) {
            eprintln!("failed to report shim refusal: {error}");
        }
    })?;
    Ok(ExitCode::from(
        u8::try_from(code.clamp(0, 255)).unwrap_or(1),
    ))
}

async fn run(config: Config) -> Result<i32, String> {
    let stdout = open_append(&config.stdout).map_err(|error| error.to_string())?;
    let stderr = open_append(&config.stderr).map_err(|error| error.to_string())?;
    prepare_socket_path(&config.socket)?;
    let listener = UnixListener::bind(&config.socket).map_err(|error| error.to_string())?;
    std::fs::set_permissions(&config.socket, std::fs::Permissions::from_mode(0o600))
        .map_err(|error| error.to_string())?;

    let mut command = Command::new(&config.program);
    command
        .args(&config.args)
        .current_dir(&config.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .kill_on_drop(false);
    command.process_group(0);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            let _ = std::fs::remove_file(&config.socket);
            return Err(format!(
                "failed to spawn {}: {error}",
                config.program.display()
            ));
        }
    };
    let Some(pgid) = child.id() else {
        let _ = std::fs::remove_file(&config.socket);
        let _ = child.kill().await;
        return Ok(1);
    };
    // `leader_exited` and `kill(-pgid)` require a positive pid. A wrapped or zero id
    // would probe the wrong process, so this launch is not a usable Harness.
    let Some(pid) = i32::try_from(pgid).ok().filter(|pid| *pid > 0) else {
        let _ = std::fs::remove_file(&config.socket);
        let _ = child.kill().await;
        return Ok(1);
    };
    let execution_ref = ProcessIdentity::capture(pgid).map_or_else(
        || format!("exec_{}", uuid::Uuid::new_v4().simple()),
        |identity| identity.encode(),
    );
    let Some(stdin) = child.stdin.take() else {
        let _ = std::fs::remove_file(&config.socket);
        let _ = child.kill().await;
        return Ok(1);
    };
    let stdin = Some(stdin);
    let ready = ShimResponse::status(ShimStatus {
        alive: true,
        pgid,
        execution_ref: execution_ref.clone(),
        exit_code: None,
    });
    if let Err(error) = write_ready(&ready) {
        // The unreaped child still pins this group. Returning Err here would send a
        // pre-launch refusal even though the Harness ran.
        let termination = terminate_process_group(&mut child, Some(pgid), CANCEL_GRACE).await;
        let _ = std::fs::remove_file(&config.socket);
        eprintln!(
            "shim ready handoff failed for pgid {pgid}: {error} (group clear: {})",
            termination.group_clear
        );
        return Ok(1);
    }

    let exit_code = serve(
        listener,
        child,
        stdin,
        pgid,
        pid,
        execution_ref,
        config.socket.clone(),
    )
    .await;
    let _ = std::fs::remove_file(&config.socket);
    Ok(exit_code)
}

struct ClientRequest {
    stream: UnixStream,
    line: Vec<u8>,
    permit: OwnedSemaphorePermit,
}

async fn serve(
    listener: UnixListener,
    mut child: Child,
    mut stdin: Option<ChildStdin>,
    pgid: u32,
    pid: i32,
    execution_ref: String,
    socket: PathBuf,
) -> i32 {
    let (requests_tx, mut requests_rx) = mpsc::channel::<ClientRequest>(CLIENT_QUEUE);
    let connections = Arc::new(Semaphore::new(MAX_CLIENT_CONNECTIONS));
    let mut socket_reap_attempted = false;
    loop {
        if !socket_reap_attempted && socket_path_missing(&socket) {
            socket_reap_attempted = true;
            let termination = terminate_process_group(&mut child, Some(pgid), CANCEL_GRACE).await;
            if termination.leader_exited {
                return 1;
            }
        }
        tokio::select! {
            biased;
            Some(request) = requests_rx.recv() => {
                if let Some(code) =
                    handle_client(request, &mut stdin, &mut child, pgid, pid, &execution_ref).await
                {
                    return code;
                }
                if leader_exited(pid) {
                    return finish_natural(&mut child, pgid).await;
                }
            }
            accepted = accept_client(&listener, &connections) => {
                match accepted {
                    Ok(Some((stream, permit))) => {
                        let requests = requests_tx.clone();
                        tokio::spawn(async move {
                            if let Some(request) = read_client(stream, permit).await {
                                let _ = requests.try_send(request);
                            }
                        });
                    }
                    Ok(None) => {}
                    Err(_) => {
                        // A permanently failing listener must not busy-spin ahead of the exit poll.
                        tokio::time::sleep(POLL).await;
                        if leader_exited(pid) {
                            return finish_natural(&mut child, pgid).await;
                        }
                        continue;
                    }
                }
                if leader_exited(pid) {
                    return finish_natural(&mut child, pgid).await;
                }
            }
            _ = tokio::time::sleep(POLL) => {
                if leader_exited(pid) {
                    return finish_natural(&mut child, pgid).await;
                }
            }
        }
    }
}

/// Accept one client only while this shim process holds a connection permit.
///
/// An over-limit socket is accepted and closed immediately rather than queued behind the
/// existing clients.
async fn accept_client(
    listener: &UnixListener,
    connections: &Arc<Semaphore>,
) -> std::io::Result<Option<(UnixStream, OwnedSemaphorePermit)>> {
    let (stream, _) = listener.accept().await?;
    match Arc::clone(connections).try_acquire_owned() {
        Ok(permit) => Ok(Some((stream, permit))),
        Err(_) => {
            drop(stream);
            Ok(None)
        }
    }
}

async fn read_client(
    mut stream: UnixStream,
    permit: OwnedSemaphorePermit,
) -> Option<ClientRequest> {
    let read = tokio::time::timeout(CLIENT_READ_BOUND, read_line(&mut stream, REQUEST_LIMIT)).await;
    match read {
        Ok(Ok(line)) => Some(ClientRequest {
            stream,
            line,
            permit,
        }),
        _ => None,
    }
}

fn prepare_socket_path(path: &std::path::Path) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_socket() => std::fs::remove_file(path)
            .map_err(|error| format!("removing stale {}: {error}", path.display())),
        Ok(_) => Err(format!(
            "{} exists and is not a Unix socket",
            path.display()
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("checking {}: {error}", path.display())),
    }
}

/// A shim whose socket pathname is gone cannot be reached by any future Worker. Preserve
/// the Harness only while a reconnect is possible; otherwise clean up its process group.
fn socket_path_missing(path: &std::path::Path) -> bool {
    matches!(
        std::fs::symlink_metadata(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    )
}

fn write_ready(response: &ShimResponse) -> std::io::Result<()> {
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer(&mut stdout, response).map_err(std::io::Error::other)?;
    stdout.write_all(b"\n")?;
    stdout.flush()
}

/// Handle one newline-JSON request on a fresh client connection. Returns an exit code only
/// when this request ended the Harness (cancel or an observed exit during status).
async fn handle_client(
    request: ClientRequest,
    stdin: &mut Option<ChildStdin>,
    child: &mut Child,
    pgid: u32,
    pid: i32,
    execution_ref: &str,
) -> Option<i32> {
    let ClientRequest {
        mut stream,
        line,
        permit,
    } = request;
    let _permit = permit;
    let request = match serde_json::from_slice::<ShimRequest>(&line) {
        Ok(request) => request,
        Err(_) => {
            let _ = reply(&mut stream, ShimResponse::error(MALFORMED_REQUEST)).await;
            return None;
        }
    };
    let mut exit_code = None;
    let response = match request {
        ShimRequest::WriteStdin { data } => match stdin.as_mut() {
            Some(pipe) => {
                // A disconnected client cannot cancel a write already in this process.
                // Bound it here too, or one full pipe prevents all status/cancel requests.
                let written = tokio::time::timeout(crate::harness::state::RESPONSE_BOUND, async {
                    pipe.write_all(data.as_bytes()).await?;
                    pipe.flush().await
                })
                .await;
                match written {
                    Ok(Ok(())) => ShimResponse::ok(),
                    // A write racing an immediate Harness exit sees a broken pipe; the
                    // Harness is already gone and its captured output still belongs to the
                    // Worker's observation, so report the write as accepted rather than a
                    // start failure. A live Harness that closed stdin still reports an error.
                    Ok(Err(_)) if leader_exited(pid) => ShimResponse::ok(),
                    Ok(Err(error)) => {
                        *stdin = None;
                        ShimResponse::error(error.to_string())
                    }
                    Err(_) => {
                        // A partial JSON record must never be joined with the next input.
                        *stdin = None;
                        ShimResponse::error("Harness stdin write timed out")
                    }
                }
            }
            None => ShimResponse::error("stdin is already closed"),
        },
        ShimRequest::CloseStdin => {
            *stdin = None;
            ShimResponse::ok()
        }
        ShimRequest::Cancel => {
            let termination = terminate_process_group(child, Some(pgid), CANCEL_GRACE).await;
            let (code, response) = cancel_outcome(termination);
            exit_code = code;
            response
        }
        ShimRequest::Status => {
            if leader_exited(pid) {
                let code = finish_natural(child, pgid).await;
                exit_code = Some(code);
                ShimResponse::status(ShimStatus {
                    alive: false,
                    pgid,
                    execution_ref: execution_ref.to_owned(),
                    exit_code: Some(code),
                })
            } else {
                ShimResponse::status(ShimStatus {
                    alive: true,
                    pgid,
                    execution_ref: execution_ref.to_owned(),
                    exit_code: None,
                })
            }
        }
    };
    let _ = reply(&mut stream, response).await;
    exit_code
}

fn cancel_outcome(termination: Termination) -> (Option<i32>, ShimResponse) {
    let exit_code = termination.leader_exited.then_some(1);
    if termination.confirmed() {
        (exit_code, ShimResponse::ok())
    } else {
        (exit_code, ShimResponse::error(CANCEL_UNCONFIRMED))
    }
}

async fn reply<W: AsyncWrite + Unpin>(
    writer: &mut W,
    response: ShimResponse,
) -> std::io::Result<()> {
    let mut encoded = serde_json::to_string(&response).map_err(std::io::Error::other)?;
    encoded.push('\n');
    tokio::time::timeout(CLIENT_WRITE_BOUND, async {
        writer.write_all(encoded.as_bytes()).await?;
        writer.flush().await
    })
    .await
    .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "shim reply timed out"))?
}

/// Reap the naturally exited Harness and clean any same-group descendants before the shim
/// exits. Forced orphan cleanup is abnormal, so it reports code 1.
async fn finish_natural(child: &mut Child, pgid: u32) -> i32 {
    if group_has_other_members(Some(pgid)) == Some(true) {
        let deadline = Instant::now() + ORPHAN_GRACE;
        while group_has_other_members(Some(pgid)) == Some(true) && Instant::now() < deadline {
            tokio::time::sleep(POLL).await;
        }
        if group_has_other_members(Some(pgid)) == Some(true) {
            let _ = terminate_pinned_group(child, Some(pgid), CANCEL_GRACE, None).await;
            await_group_settled(pgid).await;
            return 1;
        }
    }
    let code = match child.wait().await {
        Ok(status) => exit_status_code(status),
        Err(_) => 1,
    };
    // The leader is already reaped, so a probe that never goes false must not pin
    // the shim. Descendants that outlive this bound are no longer our child group.
    await_group_settled(pgid).await;
    code
}

/// Wait until `live` is false or `budget` elapses. Callers use this anywhere a process-group
/// probe can stay true without the original group still existing.
async fn wait_until(mut live: impl FnMut() -> bool, budget: Duration) {
    let deadline = Instant::now() + budget;
    while live() && Instant::now() < deadline {
        tokio::time::sleep(POLL).await;
    }
}

async fn await_group_settled(pgid: u32) {
    wait_until(|| group_alive(Some(pgid)), GROUP_SETTLE).await;
}

#[cfg(unix)]
fn exit_status_code(status: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn shim_connection_cap_closes_excess_clients() {
        let directory = tempfile::tempdir().expect("temp dir");
        let socket = directory.path().join("shim.sock");
        let listener = UnixListener::bind(&socket).expect("bind shim socket");
        let connections = Arc::new(Semaphore::new(1));

        let first = UnixStream::connect(&socket).await.expect("first client");
        let (accepted, permit) = accept_client(&listener, &connections)
            .await
            .expect("accept first")
            .expect("first connection fits");
        let mut excess = UnixStream::connect(&socket).await.expect("excess client");
        assert!(
            accept_client(&listener, &connections)
                .await
                .expect("accept excess")
                .is_none(),
            "a full connection budget rejects the accepted socket"
        );
        assert_eq!(connections.available_permits(), 0);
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
        let (replacement_stream, replacement_permit) = accept_client(&listener, &connections)
            .await
            .expect("accept replacement")
            .expect("releasing a permit admits a later connection");
        assert_eq!(connections.available_permits(), 0);
        drop((first, replacement, replacement_stream, replacement_permit));
    }

    #[tokio::test]
    async fn failed_client_read_releases_connection_permit() {
        let directory = tempfile::tempdir().expect("temp dir");
        let socket = directory.path().join("shim.sock");
        let listener = UnixListener::bind(&socket).expect("bind shim socket");
        let connections = Arc::new(Semaphore::new(1));

        let client = UnixStream::connect(&socket).await.expect("client");
        let (stream, permit) = accept_client(&listener, &connections)
            .await
            .expect("accept client")
            .expect("client fits");
        assert_eq!(connections.available_permits(), 0);
        drop(client);

        let request = tokio::time::timeout(Duration::from_secs(1), read_client(stream, permit))
            .await
            .expect("a closed client read returns promptly");
        assert!(request.is_none());
        assert_eq!(
            connections.available_permits(),
            1,
            "the connection task releases its permit when the client leaves"
        );
    }

    async fn spawn_serve(
        script: &str,
    ) -> (tempfile::TempDir, PathBuf, tokio::task::JoinHandle<i32>) {
        let dir = tempfile::tempdir().expect("temp dir");
        let socket = dir.path().join("shim.sock");
        let listener = UnixListener::bind(&socket).expect("bind shim socket");
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", script])
            .current_dir(dir.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        command.process_group(0);
        let mut child = command.spawn().expect("spawn test harness");
        let pgid = child.id().expect("child pid");
        let pid = i32::try_from(pgid).expect("pid");
        let stdin = child.stdin.take();
        let server = tokio::spawn(serve(
            listener,
            child,
            stdin,
            pgid,
            pid,
            "exec_test".to_owned(),
            socket.clone(),
        ));
        (dir, socket, server)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn serve_enforces_the_connection_cap_and_reclaims_permits() {
        let (_dir, socket, server) = spawn_serve("exec sleep 30").await;
        let mut partial = Vec::with_capacity(MAX_CLIENT_CONNECTIONS);
        for _ in 0..MAX_CLIENT_CONNECTIONS {
            let mut stream = UnixStream::connect(&socket).await.expect("connect partial");
            stream
                .write_all(b"{")
                .await
                .expect("hold one connection slot");
            partial.push(stream);
        }

        let mut excess = UnixStream::connect(&socket).await.expect("connect excess");
        let mut byte = [0_u8; 1];
        let read = tokio::time::timeout(Duration::from_secs(2), excess.read(&mut byte))
            .await
            .expect("the connection beyond the cap closes promptly")
            .expect("read excess client");
        assert_eq!(read, 0);

        drop(partial);
        let client = crate::shim::ShimClient::new(socket);
        let status = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match client.status().await {
                    Ok(status) => return status,
                    Err(_) => tokio::time::sleep(Duration::from_millis(10)).await,
                }
            }
        })
        .await
        .expect("closing partial clients releases connection permits");
        assert!(status.alive);

        client.cancel().await.expect("cancel");
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), server)
                .await
                .expect("shim exits after cancel")
                .expect("shim task"),
            1
        );
    }

    #[tokio::test]
    async fn stuck_group_probe_cannot_wait_forever() {
        let started = Instant::now();
        wait_until(|| true, Duration::from_millis(40)).await;
        let elapsed = started.elapsed();
        assert!(elapsed >= Duration::from_millis(40), "{elapsed:?}");
        assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    }

    #[tokio::test]
    async fn clear_group_probe_returns_without_burning_the_budget() {
        let started = Instant::now();
        wait_until(|| false, Duration::from_secs(30)).await;
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test]
    async fn stalled_socket_reply_is_bounded() {
        let (client, mut server) = tokio::io::duplex(1);
        let response = ShimResponse::status(ShimStatus {
            alive: true,
            pgid: 1,
            execution_ref: "exec_test".to_owned(),
            exit_code: None,
        });
        let error = tokio::time::timeout(
            CLIENT_WRITE_BOUND + Duration::from_secs(2),
            reply(&mut server, response),
        )
        .await
        .expect("the reply write must time out before the outer test bound")
        .expect_err("a client that never reads must not block the reply forever");
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        drop(client);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn malformed_request_reply_is_fixed_and_does_not_echo_input() {
        let (_dir, socket, server) = spawn_serve("exec sleep 30").await;
        let attacker_input = "x".repeat(64 * 1024);
        let payload = format!(r#"{{"op":"{attacker_input}"}}"#);
        let mut stream = UnixStream::connect(&socket).await.expect("connect");
        stream
            .write_all(payload.as_bytes())
            .await
            .expect("write malformed request");
        stream.write_all(b"\n").await.expect("write newline");
        let response = tokio::time::timeout(
            Duration::from_secs(2),
            crate::shim::read_response(&mut stream),
        )
        .await
        .expect("malformed request must receive a reply")
        .expect("valid reply frame");
        assert!(!response.ok);
        let message = response
            .error
            .expect("malformed reply carries a diagnostic");
        assert_eq!(message, MALFORMED_REQUEST);
        assert!(!message.contains("xxxx"));
        assert!(message.len() <= 64);

        let client = crate::shim::ShimClient::new(socket);
        let status = tokio::time::timeout(Duration::from_secs(1), client.status())
            .await
            .expect("status must still be served after a malformed request")
            .expect("status reply");
        assert!(status.alive);
        client.cancel().await.expect("cancel");
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), server)
                .await
                .expect("shim exits after cancel")
                .expect("shim task"),
            1
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fragmented_client_frame_is_reassembled_and_executed() {
        let (dir, socket, server) =
            spawn_serve("IFS= read -r line; printf '%s' \"$line\" > stdin.log; exec sleep 30")
                .await;
        let mut stream = UnixStream::connect(&socket).await.expect("connect");
        let mut frame = serde_json::to_vec(&ShimRequest::WriteStdin {
            data: "fragmented\n".to_owned(),
        })
        .expect("encode request");
        frame.push(b'\n');
        let split = frame.len() / 2;
        stream
            .write_all(&frame[..split])
            .await
            .expect("write first fragment");
        tokio::time::sleep(Duration::from_millis(20)).await;
        stream
            .write_all(&frame[split..])
            .await
            .expect("write second fragment");

        let response = tokio::time::timeout(
            Duration::from_secs(2),
            crate::shim::read_response(&mut stream),
        )
        .await
        .expect("a complete frame receives a reply")
        .expect("valid reply frame");
        assert!(response.ok);

        let received = dir.path().join("stdin.log");
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if std::fs::read_to_string(&received).is_ok_and(|line| line == "fragmented") {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the reassembled write reaches the Harness stdin");

        let client = crate::shim::ShimClient::new(socket);
        assert!(client.status().await.expect("status").alive);
        client.cancel().await.expect("cancel");
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), server)
                .await
                .expect("shim exits after cancel")
                .expect("shim task"),
            1
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn partial_client_frames_do_not_starve_control_or_exit() {
        let (_dir, socket, server) = spawn_serve("exec sleep 30").await;
        let mut partial = Vec::new();
        for _ in 0..4 {
            let mut stream = UnixStream::connect(&socket).await.expect("connect partial");
            stream
                .write_all(br#"{"op":"sta"#)
                .await
                .expect("write partial request");
            partial.push(stream);
        }

        let client = crate::shim::ShimClient::new(socket);
        let status = tokio::time::timeout(Duration::from_secs(1), client.status())
            .await
            .expect("status must not wait for partial frames")
            .expect("status reply");
        assert!(status.alive);

        let cancel_started = tokio::time::Instant::now();
        tokio::time::timeout(Duration::from_secs(3), client.cancel())
            .await
            .expect("cancel must not wait for partial frames")
            .expect("cancel reply");
        assert!(cancel_started.elapsed() < CANCEL_ACK_BOUND);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), server)
                .await
                .expect("shim exits after cancel")
                .expect("shim task"),
            1
        );
        drop(partial);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn partial_client_frames_do_not_delay_natural_exit() {
        let (_dir, socket, server) = spawn_serve("sleep 1").await;
        let mut partial = Vec::new();
        for _ in 0..4 {
            let mut stream = UnixStream::connect(&socket).await.expect("connect partial");
            stream
                .write_all(br#"{"op":"write_stdin","data":"#)
                .await
                .expect("write partial request");
            partial.push(stream);
        }
        let code = tokio::time::timeout(Duration::from_secs(3), server)
            .await
            .expect("natural exit must not wait for partial client frames")
            .expect("shim task");
        assert_eq!(code, 0);
        drop(partial);
    }

    struct GroupGuard(Option<i32>);

    impl GroupGuard {
        fn new(pgid: i32) -> Self {
            Self(Some(pgid))
        }

        fn disarm(&mut self) {
            self.0 = None;
        }
    }

    impl Drop for GroupGuard {
        fn drop(&mut self) {
            if let Some(pgid) = self.0 {
                // SAFETY: this test-created group is killed as a last resort if an assertion
                // fails before the shim confirms cleanup.
                unsafe { libc::kill(-pgid, libc::SIGKILL) };
            }
        }
    }

    async fn read_pid(path: &std::path::Path) -> i32 {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Ok(text) = std::fs::read_to_string(path) {
                    if let Ok(pid) = text.trim().parse::<i32>() {
                        return pid;
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("pid file {} was not written", path.display()))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancel_sigkills_term_immune_descendants_and_confirms_group_clear() {
        let (dir, socket, server) = spawn_serve(
            "echo $$ > leader.pid; /bin/sh -c 'trap \"\" TERM; exec sleep 30' & \
             echo $! > child.pid; wait",
        )
        .await;
        let pgid = read_pid(&dir.path().join("leader.pid")).await;
        let mut guard = GroupGuard::new(pgid);
        let child_pid = read_pid(&dir.path().join("child.pid")).await;
        assert!(group_alive(Some(pgid as u32)));
        // SAFETY: signal zero only probes the descendant created by this test.
        assert_eq!(unsafe { libc::kill(child_pid, 0) }, 0);

        crate::shim::ShimClient::new(socket)
            .cancel()
            .await
            .expect("cancel confirms cleanup");
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(4), server)
                .await
                .expect("shim exits after cancel")
                .expect("shim task"),
            1
        );
        assert!(
            !group_alive(Some(pgid as u32)),
            "the whole original process group is gone"
        );
        // SAFETY: signal zero only probes the descendant created by this test.
        assert_ne!(unsafe { libc::kill(child_pid, 0) }, 0);
        guard.disarm();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn natural_exit_with_a_descendant_forces_group_cleanup() {
        let (dir, _socket, server) =
            spawn_serve("echo $$ > leader.pid; sleep 30 & echo $! > child.pid; exit 0").await;
        let pgid = read_pid(&dir.path().join("leader.pid")).await;
        let mut guard = GroupGuard::new(pgid);
        let child_pid = read_pid(&dir.path().join("child.pid")).await;
        assert!(group_alive(Some(pgid as u32)));

        assert_eq!(
            tokio::time::timeout(Duration::from_secs(6), server)
                .await
                .expect("shim bounds orphan cleanup")
                .expect("shim task"),
            1,
            "forced descendant cleanup is reported as an abnormal exit"
        );
        assert!(!group_alive(Some(pgid as u32)));
        // SAFETY: signal zero only probes the descendant created by this test.
        assert_ne!(unsafe { libc::kill(child_pid, 0) }, 0);
        guard.disarm();
    }

    #[test]
    fn cancel_requires_confirmed_termination_without_extra_settle_wait() {
        let confirmed = cancel_outcome(Termination {
            leader_exited: true,
            group_clear: true,
        });
        assert_eq!(confirmed.0, Some(1));
        assert!(confirmed.1.ok);
        assert!(confirmed.1.error.is_none());

        let leader_gone_group_live = cancel_outcome(Termination {
            leader_exited: true,
            group_clear: false,
        });
        assert_eq!(leader_gone_group_live.0, Some(1));
        assert!(!leader_gone_group_live.1.ok);
        assert_eq!(
            leader_gone_group_live.1.error.as_deref(),
            Some(CANCEL_UNCONFIRMED)
        );

        let leader_live = cancel_outcome(Termination {
            leader_exited: false,
            group_clear: false,
        });
        assert_eq!(leader_live.0, None);
        assert!(!leader_live.1.ok);
        assert_eq!(leader_live.1.error.as_deref(), Some(CANCEL_UNCONFIRMED));
    }
}
