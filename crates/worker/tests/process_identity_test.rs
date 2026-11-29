//! Durable `ExecutionRef` identity for cancel after restart: encoding round-trip, probing
//! a recorded process group, and cancelling a group this runner never spawned.

#![cfg(unix)]

use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use myrlet_protocol::delivery::CancelState;
use myrlet_protocol::id::ExecutionRef;
use myrlet_worker::process_group::{probe_identity, Probe, ProcessIdentity};
use myrlet_worker::ProcessRunner;

/// Spawn a script in its own process group outside any runner, the way an execution
/// started by a Worker that has since restarted looks from the outside.
fn spawn_grouped(script: &str) -> Child {
    Command::new("/bin/sh")
        .args(["-c", script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .expect("spawn grouped process")
}

fn identity_of(child: &Child) -> ProcessIdentity {
    ProcessIdentity::capture(child.id()).expect("capture process identity")
}

/// Whether a process with `pid` currently exists.
fn process_alive(pid: i32) -> bool {
    // SAFETY: `kill(pid, 0)` only probes for the process; it accesses no memory.
    let result = unsafe { libc::kill(pid, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Kill the whole group and reap the leader, so no test leaves a process behind.
fn kill_group_and_reap(child: &mut Child) {
    // SAFETY: a negative pid targets the process group this child leads (`process_group(0)`);
    // `kill` takes two integers and has no memory-safety preconditions.
    unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
    let _ = child.wait();
}

/// Poll until the leader is gone even if a stray descendant kept the group alive briefly.
fn assert_leader_gone(pid: i32) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if !process_alive(pid) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("process {pid} survived");
}

#[test]
fn identity_round_trips_through_the_execution_ref() {
    let identity = ProcessIdentity {
        boot_id: "boot-1".to_owned(),
        pgid: 4242,
        leader_start: "987654".to_owned(),
    };
    let text = identity.encode();
    assert_eq!(text, "pg:boot-1:4242:987654");

    let execution_ref = ExecutionRef::new(text);
    assert_eq!(
        ProcessIdentity::parse(execution_ref.as_str()),
        Some(identity),
        "a captured identity survives encoding into the opaque reference"
    );

    // Anything this module did not encode carries no provable identity.
    for text in [
        "exec_deadbeef",
        "pg:",
        "pg:boot:0:1",
        "pg:boot:x:1",
        "pg:boot:1:",
    ] {
        assert_eq!(ProcessIdentity::parse(text), None, "rejects {text:?}");
    }
}

#[test]
fn probe_reports_alive_for_the_running_group_leader() {
    let mut child = spawn_grouped("exec sleep 30");
    let identity = identity_of(&child);

    assert_eq!(probe_identity(&identity), Probe::Alive);
    kill_group_and_reap(&mut child);
}

#[test]
fn probe_reports_gone_for_an_exited_process() {
    let mut child = spawn_grouped("exec sleep 30");
    let identity = identity_of(&child);
    kill_group_and_reap(&mut child);

    assert_eq!(probe_identity(&identity), Probe::Gone);
}

#[test]
fn probe_reports_gone_when_the_boot_id_differs() {
    let mut child = spawn_grouped("exec sleep 30");
    let mut identity = identity_of(&child);
    identity.boot_id = "a-different-boot".to_owned();

    assert_eq!(
        probe_identity(&identity),
        Probe::Gone,
        "a reboot proves every recorded process ended"
    );
    kill_group_and_reap(&mut child);
}

#[test]
fn probe_reports_unprovable_for_a_mismatched_start_time() {
    let mut child = spawn_grouped("exec sleep 30");
    let mut identity = identity_of(&child);
    identity.leader_start = "0".to_owned();

    assert_eq!(probe_identity(&identity), Probe::Unprovable);
    kill_group_and_reap(&mut child);
}

/// The restart path: a fresh runner has no in-memory handle, but the recorded identity is
/// still provable, so the cancel terminates the group and only then confirms.
#[tokio::test]
async fn fresh_runner_cancels_a_foreign_but_proven_group() {
    let mut child = spawn_grouped("exec sleep 30");
    let pid = child.id() as i32;
    let identity = identity_of(&child);
    let execution_ref = ExecutionRef::new(identity.encode());

    // The process is not this runner's child, but something must reap it once it dies.
    let reaper = std::thread::spawn(move || {
        let _ = child.wait();
    });
    let runner = ProcessRunner::new();
    assert_eq!(runner.cancel(&execution_ref).await, CancelState::Confirmed);
    reaper.join().expect("reaper thread");

    assert_leader_gone(pid);
}

/// A reference whose group is already gone confirms without signalling anything.
#[tokio::test]
async fn cancel_of_a_gone_execution_is_confirmed() {
    let mut child = spawn_grouped("exec sleep 30");
    let identity = identity_of(&child);
    kill_group_and_reap(&mut child);
    let execution_ref = ExecutionRef::new(identity.encode());

    let runner = ProcessRunner::new();
    assert_eq!(runner.cancel(&execution_ref).await, CancelState::Confirmed);
}

/// Identity that cannot be proven must never be signalled, so the cancel stays uncertain
/// and the process keeps running.
#[tokio::test]
async fn cancel_of_an_unprovable_execution_never_signals() {
    let mut child = spawn_grouped("exec sleep 30");
    let pid = child.id() as i32;
    let mut identity = identity_of(&child);
    identity.leader_start = "0".to_owned();
    let execution_ref = ExecutionRef::new(identity.encode());

    let runner = ProcessRunner::new();
    assert_eq!(runner.cancel(&execution_ref).await, CancelState::Uncertain);
    assert!(
        process_alive(pid),
        "an unprovable identity must never reach the process group"
    );
    kill_group_and_reap(&mut child);
}

/// A reference this runner cannot decode is not an execution it may touch.
#[tokio::test]
async fn cancel_of_an_opaque_legacy_reference_is_uncertain() {
    let runner = ProcessRunner::new();
    let execution_ref = ExecutionRef::new("exec_0123456789abcdef");
    assert_eq!(runner.cancel(&execution_ref).await, CancelState::Uncertain);
}
