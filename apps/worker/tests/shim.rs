//! Integration tests for the standalone `myrlet-shim` binary, the compatible `worker shim`
//! subcommand, and the `shim.sock` protocol.

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

struct Shim {
    _temp: tempfile::TempDir,
    dir: PathBuf,
    socket: PathBuf,
    child: tokio::process::Child,
    ready: Value,
}

#[derive(Clone, Copy, Debug)]
enum ShimBinary {
    Standalone,
    WorkerSubcommand,
}

impl ShimBinary {
    fn command(self) -> tokio::process::Command {
        match self {
            Self::Standalone => tokio::process::Command::new(env!("CARGO_BIN_EXE_myrlet-shim")),
            Self::WorkerSubcommand => {
                let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_worker"));
                command.arg("shim");
                command
            }
        }
    }
}

fn shim_command(binary: ShimBinary, dir: &Path, script: &str) -> tokio::process::Command {
    let mut command = binary.command();
    command
        .arg("--socket")
        .arg(dir.join("shim.sock"))
        .arg("--stdout")
        .arg(dir.join("events.jsonl"))
        .arg("--stderr")
        .arg(dir.join("stderr.log"))
        .arg("--cwd")
        .arg(dir)
        .arg("--")
        .arg("/bin/sh")
        .arg("-c")
        .arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

#[tokio::test]
async fn closed_ready_pipe_terminates_unhanded_group() {
    let temp = tempfile::tempdir().unwrap();
    // Close before spawn so the shim cannot win a race with the reader.
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let child = shim_command(ShimBinary::Standalone, temp.path(), "exec sleep 30")
        .stdout(writer)
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let output = tokio::time::timeout(Duration::from_secs(12), child.wait_with_output())
        .await
        .expect("shim did not clean up the failed launch")
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let diagnostic = String::from_utf8(output.stderr).unwrap();
    let (pgid, _) = diagnostic
        .strip_prefix("shim ready handoff failed for pgid ")
        .unwrap_or_else(|| panic!("{diagnostic}"))
        .split_once(':')
        .unwrap();
    let pgid: i32 = pgid.parse().unwrap();
    assert!(pgid > 0);
    // SAFETY: signal zero only probes the group reported by this shim.
    assert_eq!(unsafe { libc::kill(-pgid, 0) }, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
    assert!(!temp.path().join("shim.sock").exists());
}

async fn spawn_shim_with(binary: ShimBinary, script: &str) -> Shim {
    let temp = tempfile::tempdir().expect("temp dir");
    let dir = temp.path().join("task");
    std::fs::create_dir(&dir).expect("task dir");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    let socket = dir.join("shim.sock");
    let mut child = shim_command(binary, &dir, script)
        .spawn()
        .expect("spawn shim");
    let stdout = child.stdout.take().expect("shim stdout");
    let mut line = String::new();
    tokio::time::timeout(
        Duration::from_secs(5),
        BufReader::new(stdout).read_line(&mut line),
    )
    .await
    .expect("shim ready within bound")
    .expect("read ready line");
    let ready: Value = serde_json::from_str(&line).expect("ready JSON");
    assert_eq!(ready["ok"], true, "shim ready: {ready:?}");
    Shim {
        _temp: temp,
        dir,
        socket,
        child,
        ready,
    }
}

async fn request(socket: &Path, request: Value) -> Value {
    let mut stream = tokio::net::UnixStream::connect(socket)
        .await
        .expect("connect shim.sock");
    let mut encoded = serde_json::to_string(&request).unwrap();
    encoded.push('\n');
    stream.write_all(encoded.as_bytes()).await.unwrap();
    stream.flush().await.unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).await.unwrap();
    assert!(!line.is_empty(), "shim replied to {request:?}");
    serde_json::from_str(&line).unwrap()
}

async fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test]
async fn stalled_harness_stdin_times_out_and_releases_the_shim_socket() {
    let mut shim = spawn_shim_with(ShimBinary::Standalone, "exec sleep 20").await;
    let reply = tokio::time::timeout(
        Duration::from_secs(10),
        request(
            &shim.socket,
            json!({"op": "write_stdin", "data": "x".repeat(2 * 1024 * 1024)}),
        ),
    )
    .await
    .expect("the shim must stop waiting for pipe capacity");
    assert_eq!(reply["ok"], false);
    assert_eq!(
        request(&shim.socket, json!({"op":"status"})).await["status"]["alive"],
        true
    );
    let next = request(&shim.socket, json!({"op":"write_stdin", "data":"next\n"})).await;
    assert_eq!(next["error"], "stdin is already closed");
    assert_eq!(
        request(&shim.socket, json!({"op":"cancel"})).await["ok"],
        true
    );
    shim.child.wait().await.expect("reap shim");
}

#[tokio::test]
async fn shim_holds_stdin_across_disconnects_and_closes_gracefully() {
    holds_stdin_across_disconnects_and_closes_gracefully(ShimBinary::WorkerSubcommand).await;
}

#[tokio::test]
async fn standalone_myrlet_shim_holds_stdin_across_disconnects_and_closes_gracefully() {
    holds_stdin_across_disconnects_and_closes_gracefully(ShimBinary::Standalone).await;
}

async fn holds_stdin_across_disconnects_and_closes_gracefully(binary: ShimBinary) {
    let mut shim = spawn_shim_with(
        binary,
        "while IFS= read -r line; do printf '%s\\n' \"$line\" >> stdin.log; done; \
         printf 'done\\n'; printf 'err\\n' >&2",
    )
    .await;
    let shim_pid = shim.child.id().expect("shim pid");
    assert_eq!(
        // SAFETY: `getsid` reads only the session ID of the child PID we spawned.
        unsafe { libc::getsid(shim_pid as i32) },
        shim_pid as i32,
        "the shim detached into its own session"
    );
    let status = &shim.ready["status"];
    let pgid = status["pgid"].as_u64().expect("pgid") as u32;
    let execution_ref = status["executionRef"].as_str().expect("executionRef");
    assert!(execution_ref.starts_with("pg:"), "{execution_ref}");
    assert_eq!(status["alive"], true);
    assert_ne!(pgid, shim_pid, "the Harness has its own process group");
    let mode = std::fs::metadata(&shim.socket)
        .expect("socket metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "shim.sock is private");

    // First client writes and disconnects.
    let reply = request(&shim.socket, json!({"op": "write_stdin", "data": "one\n"})).await;
    assert_eq!(reply["ok"], true, "{reply:?}");
    wait_until("first stdin line", || {
        std::fs::read_to_string(shim.dir.join("stdin.log")).is_ok_and(|text| text == "one\n")
    })
    .await;

    // A fresh client reconnects later and writes again: stdin stayed open.
    let status = request(&shim.socket, json!({"op": "status"})).await;
    assert_eq!(status["ok"], true);
    assert_eq!(status["status"]["alive"], true);
    assert_eq!(status["status"]["pgid"], pgid);
    assert_eq!(status["status"]["executionRef"], execution_ref);
    let reply = request(&shim.socket, json!({"op": "write_stdin", "data": "two\n"})).await;
    assert_eq!(reply["ok"], true, "{reply:?}");
    wait_until("second stdin line", || {
        std::fs::read_to_string(shim.dir.join("stdin.log")).is_ok_and(|text| text == "one\ntwo\n")
    })
    .await;

    // Closing stdin is the orderly Harness EOF exit.
    let reply = request(&shim.socket, json!({"op": "close_stdin"})).await;
    assert_eq!(reply["ok"], true, "{reply:?}");
    let status = tokio::time::timeout(Duration::from_secs(5), shim.child.wait())
        .await
        .expect("shim exits after Harness EOF")
        .expect("wait shim");
    assert!(status.success(), "shim exit status {status:?}");
    assert_eq!(
        std::fs::read_to_string(shim.dir.join("events.jsonl")).unwrap(),
        "done\n"
    );
    assert_eq!(
        std::fs::read_to_string(shim.dir.join("stderr.log")).unwrap(),
        "err\n"
    );
    assert!(!shim.socket.exists(), "the shim removes its socket on exit");
}

#[tokio::test]
async fn shim_cancel_terminates_the_harness_process_group() {
    cancel_terminates_the_harness_process_group(ShimBinary::WorkerSubcommand).await;
}

#[tokio::test]
async fn unlinking_the_socket_reaps_the_unreachable_harness_group() {
    let mut shim = spawn_shim_with(ShimBinary::Standalone, "exec sleep 30").await;
    let pgid = shim.ready["status"]["pgid"].as_u64().expect("pgid") as i32;

    std::fs::remove_file(&shim.socket).expect("unlink shim.sock");
    let status = tokio::time::timeout(Duration::from_secs(12), shim.child.wait())
        .await
        .expect("shim exits after losing its socket path")
        .expect("wait shim");
    assert_eq!(
        status.code(),
        Some(1),
        "forced cleanup reports abnormal exit"
    );
    // SAFETY: signal zero only probes the process group reported by this shim.
    assert_eq!(unsafe { libc::kill(-pgid, 0) }, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH),
        "the Harness process group is gone"
    );
}

#[tokio::test]
async fn standalone_myrlet_shim_cancel_terminates_the_harness_process_group() {
    cancel_terminates_the_harness_process_group(ShimBinary::Standalone).await;
}

async fn cancel_terminates_the_harness_process_group(binary: ShimBinary) {
    let mut shim =
        spawn_shim_with(binary, "trap '' TERM; sleep 30 & echo $! > child.pid; wait").await;
    let pgid = shim.ready["status"]["pgid"].as_u64().expect("pgid") as u32;
    wait_until("background descendant", || {
        std::fs::read_to_string(shim.dir.join("child.pid"))
            .is_ok_and(|text| !text.trim().is_empty())
    })
    .await;
    let child_pid: i32 = std::fs::read_to_string(shim.dir.join("child.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: `kill(negative pgid, 0)` only probes the process group's existence.
    assert_eq!(unsafe { libc::kill(-(pgid as i32), 0) }, 0);

    let reply = request(&shim.socket, json!({"op": "cancel"})).await;
    assert_eq!(reply["ok"], true, "{reply:?}");
    let status = tokio::time::timeout(Duration::from_secs(12), shim.child.wait())
        .await
        .expect("shim exits after cancel")
        .expect("wait shim");
    assert_eq!(
        status.code(),
        Some(1),
        "cancelled shim reports abnormal exit"
    );
    assert_ne!(
        // SAFETY: signal 0 only probes existence of the Harness group we created.
        unsafe { libc::kill(-(pgid as i32), 0) },
        0,
        "the whole Harness process group is gone"
    );
    assert_ne!(
        // SAFETY: signal 0 only probes existence of the recorded descendant PID.
        unsafe { libc::kill(child_pid, 0) },
        0,
        "the descendant ignoring SIGTERM was killed"
    );
    assert!(
        !shim.socket.exists(),
        "the shim removes its socket after cancel"
    );
}
