//! Low-level process and task-directory helpers shared by the Worker integration tests.
//!
//! Each test binary compiles this module separately, so a helper a given binary does not
//! use is expected rather than dead.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::Duration;

use protocol::{ControlOperation, TaskControlPayload, TaskId};
use serde_json::Value;

/// A `worker/tasks/` directory prepared exactly as the daemon prepares it.
pub(crate) fn tasks_dir(root: &Path) -> PathBuf {
    let worker_dir = root.join("worker");
    protocol::ensure_private_dir(&worker_dir).expect("private worker dir");
    let tasks = worker_dir.join("tasks");
    protocol::ensure_private_dir(&tasks).expect("private tasks dir");
    tasks
}

/// Whether a process with `pid` currently exists.
pub(crate) fn process_alive(pid: i32) -> bool {
    // SAFETY: `kill(pid, 0)` only probes for the process; it accesses no memory.
    let result = unsafe { libc::kill(pid, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Kill every process in `pgid` with `SIGKILL`.
pub(crate) fn kill_group(pgid: i32) {
    // SAFETY: a negative pid targets the process group; `kill` takes two integers and has
    // no memory-safety preconditions.
    unsafe { libc::kill(-pgid, libc::SIGKILL) };
}

/// Kill the whole group and reap the leader, so no test leaves a process behind.
pub(crate) fn kill_group_and_reap(child: &mut Child) {
    kill_group(child.id() as i32);
    let _ = child.wait();
}

/// Supply the same checkpoint handshake as the daemon when testing the driver in isolation.
pub(crate) fn lifecycle() -> execution::LifecycleSender {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<execution::RoundSignal>();
    tokio::spawn(async move {
        while let Some(signal) = rx.recv().await {
            let _ = signal.persisted.send(());
        }
    });
    tx
}

/// The Task id used by the scripted native-Harness protocol tests.
pub(crate) const NATIVE_TASK_ID: &str = "N4B7A84A56W85H5E";

fn control_payload(
    id: &str,
    operation: ControlOperation,
    message: Option<&str>,
) -> TaskControlPayload {
    TaskControlPayload {
        task_id: TaskId::new(NATIVE_TASK_ID).unwrap(),
        request_id: id.to_owned(),
        operation,
        message: message.map(str::to_owned),
        after_round: None,
    }
}

pub(crate) fn append(id: &str, message: &str) -> TaskControlPayload {
    control_payload(id, ControlOperation::Append, Some(message))
}

pub(crate) fn interrupt(id: &str) -> TaskControlPayload {
    control_payload(id, ControlOperation::Interrupt, None)
}

pub(crate) fn close(id: &str) -> TaskControlPayload {
    control_payload(id, ControlOperation::Close, None)
}

/// Every stdin record the fake Harness received, in order.
pub(crate) fn stdin_records(task_dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(task_dir.join("stdin.log"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

pub(crate) async fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    for _ in 0..500 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for {what}");
}

pub(crate) async fn ended(
    exited: &mut tokio::sync::mpsc::Receiver<execution::HandlingEnded>,
) -> execution::HandlingEnded {
    tokio::time::timeout(Duration::from_secs(20), exited.recv())
        .await
        .expect("handling ends")
        .expect("end event")
}
