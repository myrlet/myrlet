//! `worker shim` subcommand: spawn one Harness, hold its stdin, and serve `shim.sock`.

use std::io::Write;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::PathBuf;
use std::process::{ExitCode, Stdio};
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::net::{UnixListener, UnixStream};
use tokio::process::{Child, ChildStdin, Command};
use tokio::time::Instant;

use super::frame::{read_line, REQUEST_LIMIT};
use super::{ShimRequest, ShimResponse, ShimStatus};
use crate::adapter::runner::open_append;
use crate::process_group::{
    group_alive, group_has_other_members, leader_exited, terminate_pinned_group,
    terminate_process_group, ProcessIdentity, CANCEL_GRACE, GROUP_SETTLE,
};

const POLL: Duration = Duration::from_millis(25);
const ORPHAN_GRACE: Duration = Duration::from_secs(2);
const CLIENT_READ_BOUND: Duration = Duration::from_secs(5);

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
    let mut stdin = Some(stdin);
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

    let exit_code = loop {
        tokio::select! {
            biased;
            accepted = listener.accept() => {
                // A permanently failing listener must not busy-spin ahead of the exit poll.
                let Ok((stream, _)) = accepted else {
                    tokio::time::sleep(POLL).await;
                    if leader_exited(pid) {
                        break finish_natural(&mut child, pgid).await;
                    }
                    continue;
                };
                if let Some(code) =
                    handle_client(stream, &mut stdin, &mut child, pgid, pid, &execution_ref).await
                {
                    break code;
                }
                // `biased` prefers accept, so a reconnecting client must not hide an exit.
                if leader_exited(pid) {
                    break finish_natural(&mut child, pgid).await;
                }
            }
            _ = tokio::time::sleep(POLL) => {
                if leader_exited(pid) {
                    break finish_natural(&mut child, pgid).await;
                }
            }
        }
    };
    let _ = std::fs::remove_file(&config.socket);
    Ok(exit_code)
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

fn write_ready(response: &ShimResponse) -> std::io::Result<()> {
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer(&mut stdout, response).map_err(std::io::Error::other)?;
    stdout.write_all(b"\n")?;
    stdout.flush()
}

/// Handle one newline-JSON request on a fresh client connection. Returns an exit code only
/// when this request ended the Harness (cancel or an observed exit during status).
async fn handle_client(
    stream: UnixStream,
    stdin: &mut Option<ChildStdin>,
    child: &mut Child,
    pgid: u32,
    pid: i32,
    execution_ref: &str,
) -> Option<i32> {
    let (read, mut write) = stream.into_split();
    let read_result = tokio::time::timeout(CLIENT_READ_BOUND, read_line(read, REQUEST_LIMIT)).await;
    let request = match read_result {
        Ok(Ok(line)) => match serde_json::from_slice::<ShimRequest>(&line) {
            Ok(request) => request,
            Err(error) => {
                let _ = reply(&mut write, ShimResponse::error(error.to_string())).await;
                return None;
            }
        },
        _ => return None,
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
            if termination.leader_exited {
                // `group_alive` stays true on `EPERM` and can also observe a recycled
                // PGID. Termination already bounded its own settle; an unbounded wait
                // here would pin the shim (and `shim.sock`) forever.
                await_group_settled(pgid).await;
                exit_code = Some(1);
                ShimResponse::ok()
            } else {
                ShimResponse::error("cancel did not confirm termination of the Harness group")
            }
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
    let _ = reply(&mut write, response).await;
    exit_code
}

async fn reply(
    writer: &mut tokio::net::unix::OwnedWriteHalf,
    response: ShimResponse,
) -> std::io::Result<()> {
    let mut encoded = serde_json::to_string(&response).map_err(std::io::Error::other)?;
    encoded.push('\n');
    writer.write_all(encoded.as_bytes()).await?;
    writer.flush().await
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
    use super::wait_until;
    use std::time::{Duration, Instant};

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
}
