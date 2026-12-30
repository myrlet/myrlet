//! Durable `ExecutionRef` identity for cancel after restart: encoding round-trip, probing
//! a recorded process group, and cancelling a group this runner never spawned.

#![cfg(unix)]

use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use execution::ProcessRunner;
use execution::{probe_identity, Probe, ProcessIdentity};
use protocol::CancelState;
use protocol::ExecutionRef;

mod support;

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

/// Poll until the leader is gone even if a stray descendant kept the group alive briefly.
fn assert_leader_gone(pid: i32) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if !support::process_alive(pid) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("process {pid} survived");
}

struct GroupKillGuard {
    pgid: i32,
    armed: bool,
}

impl Drop for GroupKillGuard {
    fn drop(&mut self) {
        if self.armed {
            support::kill_group(self.pgid);
        }
    }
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
    support::kill_group_and_reap(&mut child);
}

#[test]
fn probe_reports_gone_for_an_exited_process() {
    let mut child = spawn_grouped("exec sleep 30");
    let identity = identity_of(&child);
    support::kill_group_and_reap(&mut child);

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
    support::kill_group_and_reap(&mut child);
}

#[test]
fn probe_reports_unprovable_for_a_mismatched_start_time() {
    let mut child = spawn_grouped("exec sleep 30");
    let mut identity = identity_of(&child);
    identity.leader_start = "0".to_owned();

    assert_eq!(probe_identity(&identity), Probe::Unprovable);
    support::kill_group_and_reap(&mut child);
}

#[test]
fn probe_requires_the_whole_group_after_the_recorded_leader_exits() {
    let directory = tempfile::tempdir().expect("temp dir");
    let gate = directory.path().join("leader-exit");
    let script = format!(
        "while [ ! -f '{}' ]; do sleep 0.02; done; exit 0",
        gate.display()
    );
    let mut leader = spawn_grouped(&script);
    let identity = identity_of(&leader);
    let pgid = identity.pgid;
    let mut guard = GroupKillGuard { pgid, armed: true };

    let mut member_command = Command::new("/bin/sleep");
    member_command
        .arg("30")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: `setpgid` is async-signal-safe and touches no Rust-managed state after
    // fork; failure is reported through `spawn()`.
    unsafe {
        member_command.pre_exec(move || {
            if libc::setpgid(0, pgid) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut member = member_command
        .spawn()
        .expect("spawn a member in the recorded group");

    assert_eq!(probe_identity(&identity), Probe::Alive);
    std::fs::write(&gate, b"exit").expect("release the leader");
    assert!(leader.wait().expect("reap the leader").success());
    assert_eq!(
        probe_identity(&identity),
        Probe::Unprovable,
        "a reaped leader with a surviving same-group member is neither alive nor gone"
    );
    assert!(
        member.try_wait().expect("probe the member").is_none(),
        "the descendant must still pin the original group"
    );

    member.kill().expect("kill the surviving member");
    member.wait().expect("reap the surviving member");
    assert_eq!(
        probe_identity(&identity),
        Probe::Gone,
        "only disappearance of the whole group proves the recorded execution gone"
    );
    guard.armed = false;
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
    support::kill_group_and_reap(&mut child);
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
        support::process_alive(pid),
        "an unprovable identity must never reach the process group"
    );
    support::kill_group_and_reap(&mut child);
}

/// A reference this runner cannot decode is not an execution it may touch.
#[tokio::test]
async fn cancel_of_an_opaque_reference_is_uncertain() {
    let runner = ProcessRunner::new();
    let execution_ref = ExecutionRef::new("exec_0123456789abcdef");
    assert_eq!(runner.cancel(&execution_ref).await, CancelState::Uncertain);
}
