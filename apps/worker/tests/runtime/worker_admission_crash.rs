//! A hard Worker crash during a slow Harness open must not lose the execution identity or
//! leave an unowned Harness: the restarted Worker reconnects the surviving shim and an
//! explicit Cancel terminates the original process group.
#![cfg(unix)]

use crate::support;

use std::os::unix::fs::PermissionsExt;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use execution::WorkerConfig;
use protocol::ExecutorKind;
use tokio::sync::watch;
use worker::runtime::WorkerRuntime;

const TASK: &str = "C9R4Q2P6S8T1V3W5";

struct DaemonGuard(Option<Child>);

impl Drop for DaemonGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// SIGKILL the Worker after the Harness process has spawned but while its native Session
/// open is still waiting. The execution reference and shim metadata persisted before the
/// open let the restarted Worker reconnect the surviving shim; an explicit Cancel ends the
/// real process group and only then converges Finish and frees the Slot.
#[tokio::test(flavor = "multi_thread")]
async fn kill_during_a_slow_native_open_is_recovered_without_an_unowned_execution() {
    let mut hub =
        support::start_with_claim_fixture(ExecutorKind::Codex, support::ClaimFixture::default())
            .await;
    let (directory, home) = support::temp_home();
    let pid_file = directory.path().join("harness.pid");
    let script = directory.path().join("codex-harness");
    std::fs::write(
        &script,
        format!("#!/bin/sh\necho $$ > '{}'\nsleep 60\n", pid_file.display()),
    )
    .expect("write fake codex");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
        .expect("make fake codex executable");
    support::write_config(
        &home,
        &format!(
            "hub: {}\nslots: 1\nexecutors:\n  - kind: codex\n    path: {}\n",
            hub.url,
            script.display()
        ),
    );
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    worker_sdk::credentials::save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &config.hub,
    )
    .expect("credentials");

    let stderr = std::fs::File::create(directory.path().join("worker.stderr")).expect("stderr");
    let mut daemon = DaemonGuard(Some(
        Command::new(env!("CARGO_BIN_EXE_worker"))
            .env("MYRLET_HOME", directory.path())
            .env_remove("MYRLET_WORKER_EXECUTION_BOUNDARY")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(stderr)
            .spawn()
            .expect("spawn worker"),
    ));
    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame(TASK));
    assert!(matches!(
        hub.next_report().await,
        support::Report::Claim { .. }
    ));

    // The fake Codex process is alive and blocked in the 30 s Session open. Its identity
    // must already be durable instead of waiting for the open to return.
    assert!(
        support::eventually(|| pid_file.exists(), Duration::from_secs(5)).await,
        "the fake Harness started"
    );
    let harness_pid: i32 = std::fs::read_to_string(&pid_file)
        .expect("pid file")
        .trim()
        .parse()
        .expect("harness pid");
    let _kills_harness = support::KillOnDrop(harness_pid);
    assert!(
        support::eventually(
            || support::stored_record(&home, TASK)
                .is_some_and(|record| record.execution_ref.is_some()),
            Duration::from_secs(5),
        )
        .await,
        "the execution reference is saved before the native open completes"
    );
    assert!(
        !support::stored_record(&home, TASK)
            .expect("record")
            .finish_pending(),
        "the still-open Harness is not reported as finished"
    );
    assert!(support::process_alive(harness_pid), "the Harness is alive");

    // Hard-kill the Worker at the admission/open boundary.
    let worker_pid = daemon.0.as_ref().expect("daemon").id();
    // SAFETY: kill takes a PID and signal and dereferences nothing.
    assert_eq!(unsafe { libc::kill(worker_pid as i32, libc::SIGKILL) }, 0);
    let status = daemon.0.as_mut().expect("daemon").wait().expect("reap");
    daemon.0 = None;
    assert!(!status.success(), "the Worker was killed abruptly");
    assert!(
        support::process_alive(harness_pid),
        "the Harness process group outlived the hard-killed Worker"
    );
    assert_eq!(
        support::occupied_slots(&home),
        vec![protocol::SlotId::new("slot-1")],
        "the recovered claim's Slot stays occupied"
    );

    // Restarting reconnects the surviving shim; the Harness stays live and no Finish is
    // fabricated. An explicit Cancel then terminates the original process group through
    // shim.sock and converges Finish, releasing the Slot.
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });
    hub.complete_restart_handshake().await;
    let heartbeat = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let frame = hub.next_frame().await;
            if frame["kind"] == "worker.heartbeat" {
                break frame;
            }
        }
    })
    .await
    .expect("heartbeat after adopting the shim");
    assert!(
        !heartbeat["payload"]["liveTaskIds"]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|id| id == TASK)),
        "the native handshake did not complete; control is unavailable"
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        support::process_alive(harness_pid),
        "the recovered Harness stays live after restart"
    );
    assert!(
        support::stored_record(&home, TASK).is_some_and(|record| !record.finish_pending()),
        "the recovered live execution is not falsely finished"
    );
    hub.send_frame(hub.cancel_frame(TASK));

    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let mut finished = false;
    while tokio::time::Instant::now() < deadline && !finished {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, hub.next_report()).await {
            Ok(support::Report::Lifecycle {
                task_id,
                event: protocol::LifecycleEvent::Finish,
                ..
            }) if task_id == TASK => finished = true,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert!(
        finished,
        "the explicit Cancel converged Finish after recovery"
    );
    assert!(
        support::eventually(
            || !support::process_alive(harness_pid),
            Duration::from_secs(5),
        )
        .await,
        "the re-adopted execution was terminated"
    );
    assert!(
        support::eventually(
            || support::occupied_slots(&home).is_empty(),
            Duration::from_secs(5),
        )
        .await,
        "the Slot is released after Finish"
    );
    support::stop_worker(worker, shutdown).await;
}
