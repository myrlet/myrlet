use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use std::process::Stdio;

use protocol::{ExecutionRef, TaskId};

use super::adopted::{cancel_adopted_shim, wait_adopted_shim, AdoptedEnd};
use super::direct::deliver_startup_prompt;
use super::open_append;
use crate::process_group::{group_alive, probe_identity, Probe, ProcessIdentity};
use crate::shim::ShimClient;

#[tokio::test]
async fn finish_retires_the_cancel_handle_but_only_reports_a_proven_exit() {
    use super::{ExecutionPhase, HandlingEnded, ProcessRunner};
    use tokio::sync::{mpsc, watch};

    let runner = ProcessRunner::new();
    let execution_ref = ExecutionRef::new("test-execution");
    for (ended, expected) in [
        (false, ExecutionPhase::Unresolved),
        (true, ExecutionPhase::Ended),
    ] {
        let (mut cancel, _confirmed) = runner.register(&execution_ref);
        let (phase, observed) = watch::channel(ExecutionPhase::Stopping);
        let (on_exit, mut events) = mpsc::channel(1);
        let event = HandlingEnded {
            reason: protocol::RoundEndReason::Terminated,
            exit_success: None,
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            execution_ref: execution_ref.clone(),
            group_gone: ended,
        };

        runner.finish(phase, on_exit, event).await;

        assert_eq!(*observed.borrow(), expected);
        assert_eq!(
            cancel.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        );
        let outcome = events
            .recv()
            .await
            .expect("the watcher outcome is delivered");
        assert_eq!(outcome.execution_ref, execution_ref);
        assert_eq!(outcome.group_gone, ended);
    }
}

#[tokio::test]
async fn unrepresentable_timeout_is_rejected_before_direct_or_shim_spawn() {
    let dir = tempfile::tempdir().unwrap();
    let task = TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    let stdout = dir.path().join("events.jsonl");
    let stderr = dir.path().join("stderr.log");
    let spec = super::SpawnSpec {
        program: std::path::Path::new("/bin/true"),
        args: &[],
        stdin: super::StdinMode::Control,
        current_dir: Some(dir.path()),
        stdout_path: &stdout,
        stderr_path: &stderr,
        timeout: Some(Duration::from_secs(u64::MAX)),
        hub_url: None,
        hub_ca_file: None,
    };
    for runner in [
        super::ProcessRunner::new(),
        super::ProcessRunner::with_shim(super::ShimProgram::Binary("/bin/true".into())),
    ] {
        let (tx, _) = tokio::sync::mpsc::channel(1);
        let result = runner.spawn("test", &task, spec, tx).await;
        assert!(matches!(
            result,
            Err(super::AdapterError::Spawn { source, .. })
                if source.kind() == std::io::ErrorKind::InvalidInput
        ));
        assert!(!stdout.exists() && !stderr.exists());
    }
}

#[tokio::test]
async fn unrepresentable_recovered_timeout_keeps_the_exit_watcher() {
    let dir = tempfile::tempdir().unwrap();
    let client = ShimClient::new(dir.path().join("missing.sock"));
    let (mut child, identity, execution_ref) = spawn_adopted_group("exec sleep 30");
    let runner = super::ProcessRunner::new();
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let _phase = runner.adopt_shim(
        execution_ref.clone(),
        TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
        client,
        999_999,
        Some(identity),
        Some(Duration::from_secs(u64::MAX)),
        tx,
    );
    child.kill().await.expect("end the recovered execution");
    let ended = tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .expect("the watcher observes the disappearance")
        .expect("the watcher did not panic");
    assert_eq!(ended.execution_ref, execution_ref);
    assert_eq!(ended.reason, protocol::RoundEndReason::Terminated);
}

#[test]
fn capture_files_are_private_and_append() {
    let directory = tempfile::tempdir().expect("temp dir");
    let path = directory.path().join("events.jsonl");
    {
        let mut file = open_append(&path).expect("create capture file");
        file.write_all(b"one\n").expect("write");
    }
    let mode = std::fs::metadata(&path)
        .expect("metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);

    {
        let mut file = open_append(&path).expect("reopen capture file");
        file.write_all(b"two\n").expect("write");
    }
    assert_eq!(
        std::fs::read_to_string(&path).expect("read capture file"),
        "one\ntwo\n"
    );
}

#[tokio::test]
async fn an_undelivered_startup_prompt_is_logged_and_does_not_abort_the_run() {
    use std::sync::{Arc, Mutex};

    use tracing_subscriber::fmt::MakeWriter;

    #[derive(Clone, Default)]
    struct Captured(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Captured {
        fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .extend_from_slice(buffer);
            Ok(buffer.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for Captured {
        type Writer = Captured;

        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    let captured = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(captured.clone())
        .finish();
    tracing::subscriber::set_global_default(subscriber)
        .expect("install the capturing subscriber for this test binary");

    // A child that exits before reading closes the read end of the pipe, so the prompt
    // write fails once the child has been reaped.
    let mut child = tokio::process::Command::new("/bin/sh")
        .arg("-c")
        .arg("exit 0")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn a child that exits without reading stdin");
    let stdin = child.stdin.take().expect("piped stdin");
    child.wait().await.expect("reap the child");

    deliver_startup_prompt(
        TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
        stdin,
        b"startup prompt".to_vec(),
    )
    .await;

    let logs = String::from_utf8(
        captured
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone(),
    )
    .expect("captured logs are UTF-8");
    assert!(
        logs.contains("startup prompt was not fully delivered"),
        "the failed delivery must be logged, captured: {logs:?}"
    );
    assert!(
        logs.contains("ABCDEFGHJKMNPQRS"),
        "the log must name the Task, captured: {logs:?}"
    );
}

#[test]
fn an_existing_permissive_capture_file_fails_closed() {
    let directory = tempfile::tempdir().expect("temp dir");
    let path = directory.path().join("stderr.log");
    std::fs::write(&path, b"{}").expect("write capture file");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");

    assert!(open_append(&path).is_err());
}

async fn fake_ok_shim(socket: &std::path::Path) -> tokio::task::JoinHandle<()> {
    let listener = tokio::net::UnixListener::bind(socket).expect("bind fake shim");
    tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (mut stream, _) = listener.accept().await.expect("accept fake shim client");
        let mut buf = [0_u8; 256];
        let _ = stream.read(&mut buf).await;
        stream
            .write_all(b"{\"ok\":true}\n")
            .await
            .expect("write fake shim reply");
        let _ = stream.flush().await;
    })
}

fn spawn_adopted_group(script: &str) -> (tokio::process::Child, ProcessIdentity, ExecutionRef) {
    let mut command = tokio::process::Command::new("/bin/sh");
    command
        .args(["-c", script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    let child = command.spawn().expect("spawn adopted group");
    let pid = child.id().expect("child pid");
    let identity = ProcessIdentity::capture(pid).expect("capture process identity");
    let execution_ref = ExecutionRef::new(identity.encode());
    (child, identity, execution_ref)
}

#[tokio::test]
async fn a_stuck_group_probe_cannot_pin_the_shim_watcher_settle() {
    let started = tokio::time::Instant::now();
    let settled = super::shim::wait_for_group(|| true, Duration::from_millis(40)).await;
    assert!(
        !settled,
        "a probe that stays true must expire the settle budget"
    );
    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_millis(40), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
}

#[tokio::test]
async fn a_clear_group_probe_returns_promptly_from_the_shim_watcher_settle() {
    let started = tokio::time::Instant::now();
    let settled = super::shim::wait_for_group(|| false, Duration::from_secs(30)).await;
    assert!(settled, "a clear group settles immediately");
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shim_natural_exit_with_live_group_stays_unresolved_without_handling_ended() {
    let dir = tempfile::tempdir().unwrap();
    let (mut live_child, identity, live_ref) = spawn_adopted_group("exec sleep 30");
    let ready = serde_json::json!({
        "ok": true,
        "status": {
            "alive": true,
            "pgid": identity.pgid,
            "executionRef": live_ref.as_str(),
        }
    });
    let shim = dir.path().join("fake-shim");
    std::fs::write(&shim, format!("#!/bin/sh\nprintf '%s\\n' '{ready}'\n")).unwrap();
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
    let task_dir = dir.path().join("task");
    std::fs::create_dir(&task_dir).unwrap();
    let stdout = task_dir.join("events.jsonl");
    let stderr = task_dir.join("stderr.log");
    let spec = super::SpawnSpec {
        program: std::path::Path::new("/bin/true"),
        args: &[],
        stdin: super::StdinMode::Control,
        current_dir: Some(&task_dir),
        stdout_path: &stdout,
        stderr_path: &stderr,
        timeout: None,
        hub_url: None,
        hub_ca_file: None,
    };
    let runner = super::ProcessRunner::with_shim(super::ShimProgram::Binary(shim));
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let mut spawned = runner
        .spawn("test", &TaskId::new("GZE2H5K8HSPRRXDP").unwrap(), spec, tx)
        .await
        .expect("fake shim reports a live Harness");
    assert_eq!(spawned.execution_ref, live_ref);
    let phase = tokio::time::timeout(
        Duration::from_secs(5),
        spawned.phase.wait_for(|phase| {
            matches!(
                *phase,
                super::ExecutionPhase::Ended | super::ExecutionPhase::Unresolved
            )
        }),
    )
    .await
    .expect("the watcher finishes without hanging")
    .expect("the phase channel stays open");
    assert_eq!(
        *phase,
        super::ExecutionPhase::Unresolved,
        "a live process group must not report Ended"
    );
    let outcome = rx
        .recv()
        .await
        .expect("the unresolved watcher hands ownership back");
    assert!(!outcome.group_gone);
    // SAFETY: negative pid targets only the isolated process group this test spawned.
    unsafe {
        libc::kill(-identity.pgid, libc::SIGKILL);
    }
    let _ = live_child.wait().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_with_an_unprovable_live_group_returns_unconfirmed_without_hanging() {
    let dir = tempfile::tempdir().unwrap();
    let client = ShimClient::new(dir.path().join("missing.sock"));
    let mut shim = tokio::process::Command::new("/bin/true").spawn().unwrap();
    shim.wait().await.unwrap();
    let (mut child, identity, _) = spawn_adopted_group("exec sleep 60");
    let unprovable = ProcessIdentity {
        leader_start: format!("{}-bogus", identity.leader_start),
        ..identity.clone()
    };
    let execution_ref = ExecutionRef::new(unprovable.encode());
    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        super::shim::cancel_shim_execution(
            &client,
            &mut shim,
            &execution_ref,
            identity.pgid as u32,
        ),
    )
    .await
    .expect("cancel must not hang on an unprovable group probe");
    assert!(
        !outcome,
        "an unprovable live group cannot be confirmed gone"
    );
    assert!(group_alive(Some(identity.pgid as u32)));
    // SAFETY: negative pid targets only the isolated process group this test spawned.
    unsafe {
        libc::kill(-identity.pgid, libc::SIGKILL);
    }
    let _ = child.wait().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reaped_shim_does_not_strand_its_verified_live_group_on_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let client = ShimClient::new(dir.path().join("missing.sock"));
    let mut shim = tokio::process::Command::new("/bin/true").spawn().unwrap();
    shim.wait().await.unwrap();
    let (mut child, identity, execution_ref) = spawn_adopted_group("exec sleep 30");
    let pid = child.id().unwrap();
    let reaper = tokio::spawn(async move { child.wait().await.unwrap() });
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        super::shim::cancel_shim_execution(&client, &mut shim, &execution_ref, pid),
    )
    .await;
    if result.is_err() {
        let _ = super::cancel_foreign_execution(&execution_ref).await;
    }
    let outcome = result.expect("live group must not be left waiting on a dead shim");
    assert!(outcome);
    assert_eq!(probe_identity(&identity), Probe::Gone);
    assert!(!reaper.await.unwrap().success());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn adopted_shim_cancel_verifies_group_and_falls_back_after_socket_ok() {
    let directory = tempfile::tempdir().expect("temp dir");
    let socket = directory.path().join("shim.sock");
    let server = fake_ok_shim(&socket).await;
    let (child, identity, execution_ref) = spawn_adopted_group("exec sleep 60");
    let reaper = tokio::spawn(async move {
        let mut child = child;
        let _ = child.wait().await;
    });
    let client = ShimClient::new(socket);
    let outcome = cancel_adopted_shim(
        &client,
        &execution_ref,
        Some(&identity),
        Duration::from_millis(50),
    )
    .await;
    assert!(
        outcome,
        "an ok socket reply alone must not confirm a live group; foreign fallback did"
    );
    assert_eq!(probe_identity(&identity), Probe::Gone);
    server.await.expect("fake shim task");
    reaper.await.expect("reaper task");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn adopted_shim_cancel_remains_unresolved_when_group_not_proven_gone() {
    let directory = tempfile::tempdir().expect("temp dir");
    let socket = directory.path().join("shim.sock");
    let server = fake_ok_shim(&socket).await;
    let (mut child, identity, _) = spawn_adopted_group("exec sleep 60");
    let unprovable = ProcessIdentity {
        leader_start: format!("{}-bogus", identity.leader_start),
        ..identity.clone()
    };
    let execution_ref = ExecutionRef::new(unprovable.encode());
    let client = ShimClient::new(socket);
    let outcome = cancel_adopted_shim(
        &client,
        &execution_ref,
        Some(&unprovable),
        Duration::from_millis(50),
    )
    .await;
    assert!(
        !outcome,
        "an ok socket reply with a live/unprovable group must stay unresolved"
    );
    assert_eq!(probe_identity(&unprovable), Probe::Unprovable);
    assert!(group_alive(Some(identity.pgid as u32)));
    // SAFETY: negative pid targets only the isolated process group this test spawned.
    unsafe {
        libc::kill(-identity.pgid, libc::SIGKILL);
    }
    let _ = child.wait().await;
    server.await.expect("fake shim task");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn adopted_shim_wait_never_fabricates_natural_exit_without_proven_gone_group() {
    let directory = tempfile::tempdir().expect("temp dir");
    let client = ShimClient::new(directory.path().join("missing.sock"));
    let (mut child, identity, _) = spawn_adopted_group("exec sleep 60");
    let unprovable = ProcessIdentity {
        leader_start: format!("{}-bogus", identity.leader_start),
        ..identity.clone()
    };
    let alive = tokio::time::timeout(
        Duration::from_millis(80),
        wait_adopted_shim(&client, 999_999, Some(&identity)),
    )
    .await;
    assert!(
        alive.is_err(),
        "a missing shim with a live Harness group must not converge as a natural exit"
    );
    let unknown = tokio::time::timeout(
        Duration::from_millis(80),
        wait_adopted_shim(&client, 999_999, Some(&unprovable)),
    )
    .await;
    assert!(
        unknown.is_err(),
        "a missing shim with an unprovable process group must not converge as a natural exit"
    );
    // SAFETY: negative pid targets only the isolated process group this test spawned.
    unsafe {
        libc::kill(-identity.pgid, libc::SIGKILL);
    }
    let _ = child.wait().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn adopted_shim_wait_accepts_proven_gone_group_when_socket_is_gone() {
    let directory = tempfile::tempdir().expect("temp dir");
    let client = ShimClient::new(directory.path().join("missing.sock"));
    let (mut child, identity, _) = spawn_adopted_group("exec sleep 60");
    // SAFETY: negative pid targets only the isolated process group this test spawned.
    unsafe {
        libc::kill(-identity.pgid, libc::SIGKILL);
    }
    let _ = child.wait().await;
    let end = tokio::time::timeout(
        Duration::from_secs(1),
        wait_adopted_shim(&client, 999_999, Some(&identity)),
    )
    .await
    .expect("proven-gone group returns promptly");
    assert!(matches!(end, AdoptedEnd::Natural { exit_code: None }));
}
