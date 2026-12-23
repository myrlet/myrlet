//! Process-group lifecycle: a leader exiting must not be mistaken for the whole group
//! ending. A descendant that inherited the original process group keeps handling alive
//! through a bounded grace, then the runner terminates the remaining group and reports the
//! abnormal end so the Slot is released (issues #72, #466).

#![cfg(unix)]

use std::time::Duration;

use execution::ProcessIdentity;
use execution::{HandlingEnded, ProcessRunner, SpawnSpec, StdinMode};
use protocol::{ExecutionRef, TaskId};
use tokio::sync::mpsc;

mod support;

/// Spawn a leader that immediately exits after starting a descendant, so the descendant
/// survives in the leader's original process group.
fn surviving_child_script() -> &'static std::path::Path {
    // `&` puts the sleep in the same process group; the shell then exits.
    std::path::Path::new("/bin/sh")
}

fn spec<'a>(
    program: &'a std::path::Path,
    args: &'a [String],
    events: &'a std::path::Path,
    stderr: &'a std::path::Path,
) -> SpawnSpec<'a> {
    SpawnSpec {
        program,
        args,
        stdin: StdinMode::Null,
        current_dir: None,
        stdout_path: events,
        stderr_path: stderr,
        timeout: None,
        hub_url: None,
        hub_ca_file: None,
    }
}

fn pgid_of(execution_ref: &ExecutionRef) -> i32 {
    ProcessIdentity::parse(execution_ref.as_str())
        .expect("the spawned execution has a provable identity")
        .pgid
}

fn gated_exit_args(gate: &std::path::Path) -> Vec<String> {
    vec![
        "-c".to_owned(),
        format!(
            "while [ ! -f '{}' ]; do sleep 0.02; done; exit 0",
            gate.display()
        ),
    ]
}

/// A process in the leader's original group whose parent remains this test process, so it
/// can be left unreaped as a zombie while the Runner still holds the group identity.
struct GroupMember(Option<std::process::Child>);

impl GroupMember {
    fn spawn_in_group(pgid: i32) -> Self {
        use std::os::unix::process::CommandExt;
        let mut command = std::process::Command::new("/bin/sleep");
        command
            .arg("30")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        // SAFETY: `setpgid` is async-signal-safe and touches no Rust-managed state after
        // fork; failure is reported through `spawn()`.
        unsafe {
            command.pre_exec(move || {
                if libc::setpgid(0, pgid) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Self(Some(
            command.spawn().expect("spawn a member in the leader group"),
        ))
    }

    fn pid(&self) -> i32 {
        i32::try_from(self.0.as_ref().expect("member present").id()).expect("pid fits i32")
    }

    async fn kill_and_leave_zombie(&self) {
        let pid = self.pid();
        // SAFETY: the PID belongs to the un-reaped child held by this test.
        assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
        wait_until_zombie(pid).await;
    }

    fn reap(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.wait();
        }
    }
}

impl Drop for GroupMember {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

async fn wait_pid_gone(pid: i32, bound: Duration) {
    let deadline = tokio::time::Instant::now() + bound;
    loop {
        // SAFETY: signal 0 only probes whether this PID still exists.
        if unsafe { libc::kill(pid, 0) } != 0 {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the leader must be reaped within {bound:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[cfg(target_os = "linux")]
async fn wait_until_zombie(pid: i32) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if process_state(pid) == Some('Z') {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the group member must become a zombie without being reaped"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[cfg(not(target_os = "linux"))]
async fn wait_until_zombie(_pid: i32) {
    tokio::time::sleep(Duration::from_millis(100)).await;
}

#[cfg(target_os = "linux")]
fn process_state(pid: i32) -> Option<char> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().next()?.chars().next()
}

/// An abnormal leader exit with a surviving same-group descendant keeps handling open
/// during a bounded grace, then terminates the remaining group, reports the abnormal end
/// with its unsuccessful exit status, and releases the Slot path.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_surviving_same_group_child_is_terminated_after_the_leader_exits() {
    let directory = tempfile::tempdir().expect("temp dir");
    let events = directory.path().join("events.jsonl");
    let stderr = directory.path().join("stderr.log");
    let args = vec!["-c".to_owned(), "sleep 30 & exit 7".to_owned()];

    let (tx, mut rx) = mpsc::channel::<HandlingEnded>(4);
    let runner = ProcessRunner::new();
    let execution_ref = runner
        .spawn(
            "process",
            &TaskId::new("EYFKX7YHX060SSXW").unwrap(),
            spec(
                surviving_child_script(),
                &args,
                events.as_path(),
                stderr.as_path(),
            ),
            tx,
        )
        .await
        .expect("spawn the leader")
        .execution_ref;
    let pgid = pgid_of(&execution_ref);

    // The leader exits almost immediately; the descendant keeps the group alive. During the
    // bounded grace no end is reported yet, the group remains alive, and the leader stays
    // unreaped as a zombie that pins the PGID for safe signaling.
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(
        rx.try_recv().is_err(),
        "no end of handling may be reported during the orphan grace while a descendant lives"
    );
    assert!(
        execution::group_alive(Some(pgid as u32)),
        "the original process group is still alive during the grace"
    );
    #[cfg(target_os = "linux")]
    assert_eq!(
        process_state(pgid),
        Some('Z'),
        "the exited leader must remain unreaped to pin the PGID before signaling"
    );

    // The bounded grace expires and the runner terminates the remaining group itself.
    let ended = tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("end of handling is reported after the bounded orphan grace")
        .expect("end-of-handling channel stays open");
    assert_eq!(ended.task_id, TaskId::new("EYFKX7YHX060SSXW").unwrap());
    assert_eq!(ended.execution_ref, execution_ref);
    assert_eq!(
        ended.reason,
        protocol::RoundEndReason::Terminated,
        "an orphaned descendant is an abnormal termination, never a clean end"
    );
    assert_eq!(
        ended.exit_success,
        Some(false),
        "the abnormal exit status drives failed/terminated convergence"
    );
    assert!(
        !execution::group_alive(Some(pgid as u32)),
        "the remaining process group is gone before handling is reported ended"
    );
}

/// Harness children inherit the same umask as ordinary children of the Worker.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_spawned_child_inherits_the_operator_umask() {
    let ordinary = std::process::Command::new("/bin/sh")
        .args(["-c", "umask"])
        .output()
        .expect("read inherited umask");
    assert!(ordinary.status.success());
    let directory = tempfile::tempdir().expect("temp dir");
    let events = directory.path().join("events.jsonl");
    let stderr = directory.path().join("stderr.log");
    let args = vec!["-c".to_owned(), "umask".to_owned()];

    let (tx, mut rx) = mpsc::channel::<HandlingEnded>(4);
    let runner = ProcessRunner::new();
    runner
        .spawn(
            "process",
            &TaskId::new("ZBKP02NAK54Q74P0").unwrap(),
            spec(
                std::path::Path::new("/bin/sh"),
                &args,
                events.as_path(),
                stderr.as_path(),
            ),
            tx,
        )
        .await
        .expect("spawn the leader");

    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("end of handling is reported")
        .expect("end-of-handling channel stays open");
    let printed = std::fs::read_to_string(&events).expect("read captured stdout");
    let expected = String::from_utf8(ordinary.stdout).expect("ordinary umask");
    assert_eq!(printed.trim(), expected.trim(), "child umask is inherited");
}

/// The ordinary path is unchanged: with no descendant, the leader exit is the group ending.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leader_exit_with_no_descendants_reports_handling_ended() {
    let directory = tempfile::tempdir().expect("temp dir");
    let events = directory.path().join("events.jsonl");
    let stderr = directory.path().join("stderr.log");
    let args = vec!["-c".to_owned(), "exit 0".to_owned()];

    let (tx, mut rx) = mpsc::channel::<HandlingEnded>(4);
    let runner = ProcessRunner::new();
    let execution_ref = runner
        .spawn(
            "process",
            &TaskId::new("6PYD3JYR7KJHVVMM").unwrap(),
            spec(
                std::path::Path::new("/bin/sh"),
                &args,
                events.as_path(),
                stderr.as_path(),
            ),
            tx,
        )
        .await
        .expect("spawn the leader")
        .execution_ref;

    let ended = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("end of handling is reported")
        .expect("end-of-handling channel stays open");
    assert_eq!(ended.execution_ref, execution_ref);
}

/// An exit-0 leader whose same-group descendant survives grace is still a forced abnormal
/// cleanup: it must report `Terminated` with `exit_success = Some(false)` so the zero-round
/// path enters failed/terminated instead of finished.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_zero_exit_leader_with_a_surviving_child_is_forced_to_failed_termination() {
    let directory = tempfile::tempdir().expect("temp dir");
    let events = directory.path().join("events.jsonl");
    let stderr = directory.path().join("stderr.log");
    let args = vec!["-c".to_owned(), "sleep 30 & exit 0".to_owned()];

    let (tx, mut rx) = mpsc::channel::<HandlingEnded>(4);
    let runner = ProcessRunner::new();
    let execution_ref = runner
        .spawn(
            "process",
            &TaskId::new("CW8Z8X0ZX8T4KQ9C").unwrap(),
            spec(
                surviving_child_script(),
                &args,
                events.as_path(),
                stderr.as_path(),
            ),
            tx,
        )
        .await
        .expect("spawn the leader")
        .execution_ref;
    let pgid = pgid_of(&execution_ref);

    let ended = tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("end of handling is reported after forced orphan cleanup")
        .expect("end-of-handling channel stays open");
    assert_eq!(ended.reason, protocol::RoundEndReason::Terminated);
    assert_eq!(
        ended.exit_success,
        Some(false),
        "forced cleanup overrides a successful leader exit status"
    );
    assert!(
        !execution::group_alive(Some(pgid as u32)),
        "the remaining process group is gone"
    );
}

/// A same-group descendant that exits on its own inside the grace is a natural group end:
/// the unreaped leader is reaped and its real successful status is preserved.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_descendant_exiting_naturally_within_grace_preserves_the_leader_status() {
    let directory = tempfile::tempdir().expect("temp dir");
    let events = directory.path().join("events.jsonl");
    let stderr = directory.path().join("stderr.log");
    let args = vec!["-c".to_owned(), "(sleep 0.2; exit 0) & exit 0".to_owned()];

    let (tx, mut rx) = mpsc::channel::<HandlingEnded>(4);
    let runner = ProcessRunner::new();
    let execution_ref = runner
        .spawn(
            "process",
            &TaskId::new("7Z5K4J3H2G1F0D9S").unwrap(),
            spec(
                surviving_child_script(),
                &args,
                events.as_path(),
                stderr.as_path(),
            ),
            tx,
        )
        .await
        .expect("spawn the leader")
        .execution_ref;

    let ended = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("natural descendant exit is observed within grace")
        .expect("end-of-handling channel stays open");
    assert_eq!(ended.reason, protocol::RoundEndReason::Terminated);
    assert_eq!(
        ended.exit_success,
        Some(true),
        "no forced cleanup occurred, so the leader's exit status is preserved"
    );
    assert!(!execution::group_alive(
        Some(pgid_of(&execution_ref) as u32)
    ));
}

/// Cancelling during the orphan grace terminates the pinned group immediately, confirms the
/// cancel when the group is gone, and reports the forced abnormal end.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_during_orphan_grace_terminates_the_pinned_group_and_confirms() {
    let directory = tempfile::tempdir().expect("temp dir");
    let events = directory.path().join("events.jsonl");
    let stderr = directory.path().join("stderr.log");
    let args = vec!["-c".to_owned(), "sleep 30 & exit 0".to_owned()];

    let (tx, mut rx) = mpsc::channel::<HandlingEnded>(4);
    let runner = ProcessRunner::new();
    let execution_ref = runner
        .spawn(
            "process",
            &TaskId::new("3E4F5G6H7J8K9M0N").unwrap(),
            spec(
                surviving_child_script(),
                &args,
                events.as_path(),
                stderr.as_path(),
            ),
            tx,
        )
        .await
        .expect("spawn the leader")
        .execution_ref;

    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(
        runner.cancel(&execution_ref).await,
        protocol::CancelState::Confirmed,
        "cancel during orphan grace terminates the pinned group"
    );
    let ended = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("end of handling follows confirmed cleanup")
        .expect("end-of-handling channel stays open");
    assert_eq!(ended.reason, protocol::RoundEndReason::Terminated);
    assert_eq!(ended.exit_success, Some(false));
}

/// A TERM-immune same-group descendant forces the KILL escalation while the zombie leader
/// still pins the PGID.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_term_immune_descendant_is_killed_while_the_leader_is_pinned() {
    let directory = tempfile::tempdir().expect("temp dir");
    let events = directory.path().join("events.jsonl");
    let stderr = directory.path().join("stderr.log");
    let args = vec![
        "-c".to_owned(),
        "(trap '' TERM; while :; do sleep 0.1; done) & exit 0".to_owned(),
    ];

    let (tx, mut rx) = mpsc::channel::<HandlingEnded>(4);
    let runner = ProcessRunner::new();
    let execution_ref = runner
        .spawn(
            "process",
            &TaskId::new("P9Q8R7S6T5V4W3X2").unwrap(),
            spec(
                surviving_child_script(),
                &args,
                events.as_path(),
                stderr.as_path(),
            ),
            tx,
        )
        .await
        .expect("spawn the leader")
        .execution_ref;
    let pgid = pgid_of(&execution_ref);

    let ended = tokio::time::timeout(Duration::from_secs(15), rx.recv())
        .await
        .expect("KILL escalation releases the Slot")
        .expect("end-of-handling channel stays open");
    assert_eq!(ended.reason, protocol::RoundEndReason::Terminated);
    assert_eq!(ended.exit_success, Some(false));
    assert!(
        !execution::group_alive(Some(pgid as u32)),
        "the TERM-immune descendant is gone after KILL"
    );
}

/// The Task's whole-execution timeout still bounds orphan cleanup: once the deadline
/// expires during the grace, the runner terminates the pinned group promptly and reports
/// Timeout (never preserving a successful/terminated classification).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_execution_timeout_during_orphan_grace_terminates_the_pinned_group() {
    let directory = tempfile::tempdir().expect("temp dir");
    let events = directory.path().join("events.jsonl");
    let stderr = directory.path().join("stderr.log");
    let args = vec![
        "-c".to_owned(),
        "(trap '' TERM; while :; do sleep 0.1; done) & exit 0".to_owned(),
    ];
    let mut spawn_spec = spec(
        surviving_child_script(),
        &args,
        events.as_path(),
        stderr.as_path(),
    );
    spawn_spec.timeout = Some(Duration::from_millis(500));

    let (tx, mut rx) = mpsc::channel::<HandlingEnded>(4);
    let runner = ProcessRunner::new();
    let execution_ref = runner
        .spawn(
            "process",
            &TaskId::new("Q1W2E3R4T5Y6X7Z8").unwrap(),
            spawn_spec,
            tx,
        )
        .await
        .expect("spawn the leader")
        .execution_ref;
    let pgid = pgid_of(&execution_ref);
    let started = tokio::time::Instant::now();

    let ended = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("timeout deadline bounds orphan cleanup")
        .expect("end-of-handling channel stays open");
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "orphan cleanup must not wait out the normal grace after the execution timeout"
    );
    assert_eq!(
        ended.reason,
        protocol::RoundEndReason::Timeout,
        "the execution deadline wins over the orphan termination"
    );
    assert_eq!(ended.exit_success, None);
    assert!(!execution::group_alive(Some(pgid as u32)));
}

/// A natural leader exit whose only remaining group member is an unreaped zombie enters
/// probe-only observation; a cancel is answered promptly as unconfirmed, and the observer
/// converges as soon as the zombie is reaped and the group disappears.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_during_natural_probe_only_observation_is_unconfirmed_and_converges() {
    let directory = tempfile::tempdir().expect("temp dir");
    let events = directory.path().join("events.jsonl");
    let stderr = directory.path().join("stderr.log");
    let gate = directory.path().join("leader-exit");
    let args = gated_exit_args(&gate);

    let (tx, mut rx) = mpsc::channel::<HandlingEnded>(4);
    let runner = ProcessRunner::new();
    let execution_ref = runner
        .spawn(
            "process",
            &TaskId::new("R2S3T4V5W6X7Y8Z9").unwrap(),
            spec(
                surviving_child_script(),
                &args,
                events.as_path(),
                stderr.as_path(),
            ),
            tx,
        )
        .await
        .expect("spawn the leader")
        .execution_ref;
    let pgid = pgid_of(&execution_ref);

    let mut member = GroupMember::spawn_in_group(pgid);
    member.kill_and_leave_zombie().await;
    std::fs::write(&gate, b"exit").expect("release the leader");
    wait_pid_gone(pgid, Duration::from_secs(5)).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        rx.try_recv().is_err(),
        "the unreaped zombie keeps the original group alive in probe-only observation"
    );

    let started = std::time::Instant::now();
    assert_eq!(
        runner.cancel(&execution_ref).await,
        protocol::CancelState::Uncertain,
        "a reaped leader cannot authorize a post-reap signal, so the cancel is unconfirmed"
    );
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "probe-only observation answers cancel promptly"
    );

    member.reap();
    let ended = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("reaping the zombie lets the probe converge")
        .expect("end-of-handling channel stays open");
    assert_eq!(ended.execution_ref, execution_ref);
    assert_eq!(ended.reason, protocol::RoundEndReason::Terminated);
    assert_eq!(ended.exit_success, Some(true));
    assert!(!execution::group_alive(Some(pgid as u32)));
}

/// Crossing the execution deadline during probe-only observation normalizes the outcome to
/// Timeout but keeps observing until the original group is actually gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timeout_during_probe_only_observation_still_waits_for_the_group_gone() {
    let directory = tempfile::tempdir().expect("temp dir");
    let events = directory.path().join("events.jsonl");
    let stderr = directory.path().join("stderr.log");
    let gate = directory.path().join("leader-exit");
    let args = gated_exit_args(&gate);
    let mut spawn_spec = spec(
        surviving_child_script(),
        &args,
        events.as_path(),
        stderr.as_path(),
    );
    spawn_spec.timeout = Some(Duration::from_millis(800));

    let (tx, mut rx) = mpsc::channel::<HandlingEnded>(4);
    let runner = ProcessRunner::new();
    let started = tokio::time::Instant::now();
    let execution_ref = runner
        .spawn(
            "process",
            &TaskId::new("S3T4V5W6X7Y8Z9A2").unwrap(),
            spawn_spec,
            tx,
        )
        .await
        .expect("spawn the leader")
        .execution_ref;
    let pgid = pgid_of(&execution_ref);

    let mut member = GroupMember::spawn_in_group(pgid);
    member.kill_and_leave_zombie().await;
    std::fs::write(&gate, b"exit").expect("release the leader");
    wait_pid_gone(pgid, Duration::from_secs(5)).await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    let after_deadline = started + Duration::from_millis(1_000);
    let now = tokio::time::Instant::now();
    if after_deadline > now {
        tokio::time::sleep_until(after_deadline).await;
    }
    assert!(
        rx.try_recv().is_err(),
        "the deadline does not fabricate an end while the original group still exists"
    );

    member.reap();
    let ended = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("the probe reports the normalized timeout after the group disappears")
        .expect("end-of-handling channel stays open");
    assert_eq!(ended.execution_ref, execution_ref);
    assert_eq!(ended.reason, protocol::RoundEndReason::Timeout);
    assert_eq!(ended.exit_success, None);
    assert!(!execution::group_alive(Some(pgid as u32)));
}

/// Forced orphan cleanup that leaves a descendant zombie unreaped does not drop the watch:
/// the Runner keeps probe-only observation and converges once that last member disappears.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forced_orphan_cleanup_with_a_lingering_zombie_converges_when_it_is_reaped() {
    let directory = tempfile::tempdir().expect("temp dir");
    let events = directory.path().join("events.jsonl");
    let stderr = directory.path().join("stderr.log");
    let gate = directory.path().join("leader-exit");
    let args = gated_exit_args(&gate);

    let (tx, mut rx) = mpsc::channel::<HandlingEnded>(4);
    let runner = ProcessRunner::new();
    let execution_ref = runner
        .spawn(
            "process",
            &TaskId::new("T4V5W6X7Y8Z9A2B3").unwrap(),
            spec(
                surviving_child_script(),
                &args,
                events.as_path(),
                stderr.as_path(),
            ),
            tx,
        )
        .await
        .expect("spawn the leader")
        .execution_ref;
    let pgid = pgid_of(&execution_ref);

    let mut member = GroupMember::spawn_in_group(pgid);
    std::fs::write(&gate, b"exit").expect("release the leader");
    wait_pid_gone(pgid, Duration::from_secs(8)).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    wait_until_zombie(member.pid()).await;
    assert!(
        rx.try_recv().is_err(),
        "the unreaped zombie descendant keeps probe-only observation alive"
    );

    member.reap();
    let ended = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("reaping the last descendant converges the forced cleanup")
        .expect("end-of-handling channel stays open");
    assert_eq!(ended.execution_ref, execution_ref);
    assert_eq!(ended.reason, protocol::RoundEndReason::Terminated);
    assert_eq!(
        ended.exit_success,
        Some(false),
        "forced orphan cleanup is abnormal even though the leader exited zero"
    );
    assert!(!execution::group_alive(Some(pgid as u32)));
}
