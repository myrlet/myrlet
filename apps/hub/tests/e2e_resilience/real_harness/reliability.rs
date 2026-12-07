//! Reliability against a real Harness: Worker SIGKILL while running and while paused, Hub
//! restart while paused, a superseded (cloned-credential) connection, duplicate controls
//! racing Cancel, Cancel during finalization, and background children at Finish.

use std::time::{Duration, Instant};

use super::env::{group_alive, group_of, line_count, RealEnv};
use super::evidence::settled_task_evidence;
use super::interaction::{outcome, pgrep, LONG, TICKS, TIMEOUT};
use super::per_harness;

/// The Task's process group, once the Worker recorded it.
fn group(env: &RealEnv, id: &str) -> libc::pid_t {
    env.wait("execution group recorded", LONG, || {
        group_of(&env.local_record(id))
    })
}

/// Worker SIGKILL during an active tool call; restart ends the execution and converges one
/// Finish with the stdout bytes and Activity/Usage replayed exactly once.
async fn worker_killed_running(kind: &'static str) {
    let mut env = RealEnv::start(kind, 1, "").await;
    let id = env.submit("Kill running", TICKS, &["--timeout-seconds", TIMEOUT]);
    env.wait_file_lines(&id, "ticks.txt", 3, LONG);
    let pgid = group(&env, &id);
    let activity_before = env.task(&id)["activityCount"].as_u64().unwrap_or(0);
    env.kill_worker();
    let bytes_at_kill = env.events(&id).len();
    tokio::time::sleep(Duration::from_secs(3)).await;
    let alive_after_kill = group_alive(pgid);
    eprintln!(
        "[evidence] {kind}: Worker SIGKILLed with {bytes_at_kill} stdout bytes, {activity_before} \
         Activity items; Harness group {pgid} alive 3 s later: {alive_after_kill}; ticks {}",
        line_count(&env.task_dir(&id).join("ticks.txt"))
    );
    let started = Instant::now();
    env.spawn_worker();
    let control = env.control(&["control", &id]);
    let task = env.wait_finished(&id, LONG);
    eprintln!(
        "[evidence] {kind}: after restart: control {:?}; finished {:?} after restart; group \
         alive {}; finishedAtMs {}",
        outcome(&control),
        started.elapsed(),
        group_alive(pgid),
        task["finishedAtMs"]
    );
    assert!(!group_alive(pgid), "the recovered group is gone");
    assert!(
        env.events(&id).len() >= bytes_at_kill,
        "events.jsonl kept its bytes"
    );
    settled_task_evidence(&env, &id).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(
        env.task(&id)["finishedAtMs"],
        task["finishedAtMs"],
        "one Finish"
    );
    assert!(
        pgrep("seq 1 90").is_empty(),
        "no tool child survives recovery"
    );
}
per_harness!(worker_killed_running);

/// Worker SIGKILL while paused: restart ends it and control is unavailable.
async fn worker_killed_paused(kind: &'static str) {
    let mut env = RealEnv::start(kind, 1, "").await;
    let id = env.submit("Kill paused", TICKS, &["--timeout-seconds", TIMEOUT]);
    env.wait_file_lines(&id, "ticks.txt", 2, LONG);
    let pause = env.control(&["pause", &id]);
    assert_eq!(outcome(&pause).0, "accepted");
    let deadline = env.local_record(&id)["interactiveWaitDeadlineMs"].clone();
    eprintln!("[evidence] {kind}: persisted wait deadline before kill: {deadline}");
    assert!(
        deadline.is_i64(),
        "the wait deadline is persisted before the answer"
    );
    let pgid = group(&env, &id);
    env.kill_worker();
    let offline = env.control(&["control", &id]);
    eprintln!(
        "[evidence] {kind}: control with the Worker dead: {:?}",
        outcome(&offline)
    );
    env.spawn_worker();
    let after = env.control(&["resume", &id]);
    let task = env.wait_finished(&id, LONG);
    eprintln!(
        "[evidence] {kind}: resume after restart {:?}; finished; group alive {}; local \
         deadline {}",
        outcome(&after),
        group_alive(pgid),
        env.local_record(&id)["interactiveWaitDeadlineMs"]
    );
    assert_ne!(
        outcome(&after).0,
        "accepted",
        "no continuation after control loss"
    );
    assert_eq!(task["status"], "finished");
    assert!(!group_alive(pgid));
    settled_task_evidence(&env, &id).await;
}
per_harness!(worker_killed_paused);

/// Hub restart while paused: control is unavailable while offline and works again after the
/// Worker reconnects; the wait deadline is not extended.
async fn hub_restart_paused(kind: &'static str) {
    let mut env = RealEnv::start(kind, 1, "").await;
    let id = env.submit("Hub restart", TICKS, &["--timeout-seconds", TIMEOUT]);
    env.wait_file_lines(&id, "ticks.txt", 2, LONG);
    let pause = env.control(&["pause", &id]);
    assert_eq!(outcome(&pause).0, "accepted");
    let deadline = pause["state"]["waitDeadlineMs"].as_i64().expect("deadline");
    env.stop_hub();
    let down = env.control(&["control", &id]);
    env.restart_hub().await;
    let early = env.control(&["control", &id]);
    eprintln!(
        "[evidence] {kind}: control with Hub down: {}; right after Hub restart: {:?}",
        super::env::short(&down),
        outcome(&early)
    );
    env.wait("Worker reconnected", Duration::from_secs(60), || {
        env.online().then_some(())
    });
    let back = env.wait("control answers again", Duration::from_secs(30), || {
        let reply = env.control(&["control", &id]);
        (reply["outcome"] == "accepted").then_some(reply)
    });
    let after = back["state"]["waitDeadlineMs"].as_i64();
    eprintln!("[evidence] {kind}: deadline before {deadline}, after reconnect {after:?}");
    assert_eq!(after, Some(deadline), "the wait deadline is not extended");
    assert_eq!(back["state"]["condition"], "paused");
    let resume = env.control(&[
        "resume",
        &id,
        "--message",
        "Do not run the command again. Reply with only the word RESUMED-OK.",
    ]);
    assert_eq!(outcome(&resume).0, "accepted");
    env.wait_finished(&id, LONG);
    settled_task_evidence(&env, &id).await;
}
per_harness!(hub_restart_paused);

/// Pause racing Cancel, then a Cancel issued as the final turn settles: one terminal
/// outcome, the group is gone and the Slot is released for the next Task.
async fn cancel_races(kind: &'static str) {
    let env = RealEnv::start(kind, 1, "").await;
    let id = env.submit("Cancel race", TICKS, &["--timeout-seconds", TIMEOUT]);
    env.wait_file_lines(&id, "ticks.txt", 2, LONG);
    let pgid = group(&env, &id);
    let (pause, cancel) = std::thread::scope(|scope| {
        let pause = scope.spawn(|| env.control(&["pause", &id, "--request-id", "race-p"]));
        let cancel = scope.spawn(|| env.cli().run(&["--json", "tasks", "cancel", &id]));
        (pause.join().expect("pause"), cancel.join().expect("cancel"))
    });
    let resume = env.control(&["resume", &id]);
    env.wait("group gone after cancel", LONG, || {
        (!group_alive(pgid)).then_some(())
    });
    eprintln!(
        "[evidence] {kind}: pause racing cancel -> pause {:?}, cancel status {}, later resume \
         {:?}, Task {}, cancelState {}",
        outcome(&pause),
        cancel["status"],
        outcome(&resume),
        env.status(&id),
        env.task(&id)["cancelState"]
    );
    assert_ne!(
        outcome(&resume).0,
        "accepted",
        "no continuation after cancel"
    );

    // Cancel right when the only turn settles (closing/finalization).
    let short = env.submit(
        "Finalizing",
        "Do not use any tools. Reply with only the word DONE.",
        &[],
    );
    let marker = match kind {
        "claude" => "\"type\":\"result\"",
        "codex" => "turn/completed",
        _ => "\"type\":\"agent_end\"",
    };
    env.wait_marker(&short, marker, LONG);
    // Either the cancel wins (`cancelled`) or Finish already did (`409 InvalidTransition`).
    let cancelled = env.control(&["cancel", &short]);
    let final_status = env.wait("finalizing Task terminal", LONG, || {
        let status = env.status(&short);
        matches!(status.as_str(), "finished" | "cancelled").then_some(status)
    });
    eprintln!(
        "[evidence] {kind}: cancel at settlement -> {} then {final_status}; local finish {}",
        cancelled.get("status").unwrap_or(&cancelled),
        env.local_record(&short)["finish"]
    );
    // The Slot is free again: a next Task is claimed and finishes.
    let next = env.submit(
        "Next",
        "Do not use any tools. Reply with only the word NEXT.",
        &[],
    );
    env.wait_finished(&next, LONG);
}
per_harness!(cancel_races);

/// A background child the Harness leaves behind: the Worker ends the execution's own process
/// group at Finish; a child the Harness detached into another group is outside that group
/// and is reported, not claimed terminated.
async fn background_child(kind: &'static str) {
    // Anchored, so only the `sleep` itself matches (never a shell whose text names it).
    const CHILD: &str = "^sleep 377$";
    let env = RealEnv::start(kind, 1, "").await;
    let id = env.submit(
        "Background",
        "Run exactly this shell command with your shell tool: (sleep 377; echo late > late.txt) > \
         /dev/null 2>&1 & echo started. Do not wait for it. Then reply with only the word BG-OK.",
        &["--timeout-seconds", TIMEOUT],
    );
    let pgid = group(&env, &id);
    let seen = env.wait("background sleep running or Task finished", LONG, || {
        if !pgrep(CHILD).is_empty() {
            Some(true)
        } else {
            (env.status(&id) == "finished").then_some(false)
        }
    });
    if !seen {
        eprintln!("[evidence] {kind}: the Harness ended the background child with its tool call");
        return;
    }
    let groups: Vec<String> = pgrep(CHILD).iter().map(|pid| group_id(pid)).collect();
    let started = Instant::now();
    env.wait_finished(&id, LONG);
    env.wait("execution group gone", LONG, || {
        (!group_alive(pgid)).then_some(())
    });
    let survivors = pgrep(CHILD);
    eprintln!(
        "[evidence] {kind}: background child in process group(s) {groups:?} (execution group \
         {pgid}); Finish {:?} after it started; `sleep 377` alive after Finish: {survivors:?}",
        started.elapsed(),
    );
    for pid in &survivors {
        let _ = std::process::Command::new("kill")
            .args(["-9", pid])
            .status();
    }
    if groups.iter().all(|group| *group == pgid.to_string()) {
        assert!(
            survivors.is_empty(),
            "a child in the execution group ends with it"
        );
    }
}
per_harness!(background_child);

/// The process-group ID of `pid`.
fn group_id(pid: &str) -> String {
    let output = std::process::Command::new("ps")
        .args(["-o", "pgid=", "-p", pid])
        .output()
        .expect("ps");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// A second process presenting a copied Worker credential supersedes the connection; it
/// never applies control for a Task it does not hold, and the original Worker converges
/// once it is the current connection again.
async fn superseded_connection(kind: &'static str) {
    let env = RealEnv::start(kind, 1, "").await;
    let id = env.submit("Fencing", TICKS, &["--timeout-seconds", TIMEOUT]);
    env.wait_file_lines(&id, "ticks.txt", 2, LONG);
    let clone = env.dir.path().join("clone-home");
    myrlet_protocol::ensure_private_dir(&clone).expect("clone home");
    myrlet_protocol::ensure_private_dir(&clone.join("worker")).expect("clone worker dir");
    let credentials = std::fs::read(env.home.join("worker/credentials.json")).expect("creds");
    myrlet_protocol::write_private_file_atomic(
        &clone.join("worker/credentials.json"),
        &credentials,
    )
    .expect("copy credential");
    let yaml = format!(
        "hub: '{}'\nslots: 1\nexecutors:\n  - kind: process\n    path: /bin/sh\n    args: ['-c', 'true']\n",
        env.hub_url
    );
    myrlet_protocol::write_private_file_atomic(&clone.join("worker/worker.yaml"), yaml.as_bytes())
        .expect("clone yaml");
    let log = std::fs::File::create(env.dir.path().join("clone.log")).expect("clone log");
    let mut cloned = crate::harness::ChildGuard(
        std::process::Command::new(env.paths().0)
            .env("MYRLET_HOME", &clone)
            .env("RUST_LOG", "info")
            .stdout(std::process::Stdio::null())
            .stderr(log)
            .spawn()
            .expect("spawn clone"),
    );
    let mut answers = std::collections::BTreeMap::<String, usize>::new();
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(12) {
        let reply = env.control(&["pause", &id]);
        let key = format!("{:?}", outcome(&reply));
        *answers.entry(key).or_default() += 1;
        if reply["outcome"] == "accepted" {
            // The original Worker held the connection: undo so the Task keeps going.
            env.control(&["resume", &id]);
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    cloned.0.kill().expect("kill clone");
    let _ = cloned.0.wait();
    let clone_log = std::fs::read_to_string(env.dir.path().join("clone.log")).unwrap_or_default();
    let worker_log =
        std::fs::read_to_string(env.dir.path().join("worker-1.log")).unwrap_or_default();
    eprintln!(
        "[evidence] {kind}: pause answers while a cloned credential competed: {answers:?}; clone \
         log mentions the Task: {}; original Worker log StaleWrite lines: {}",
        clone_log.contains(&id),
        worker_log.matches("StaleWrite").count()
    );
    let back = env.wait(
        "original Worker answers again",
        Duration::from_secs(60),
        || {
            let reply = env.control(&["control", &id]);
            (reply["outcome"] == "accepted").then_some(reply)
        },
    );
    assert!(back["state"].is_object());
    let cancelled = env.control(&["cancel", &id]);
    env.wait("Task terminal", LONG, || {
        matches!(env.status(&id).as_str(), "cancelled" | "finished").then_some(())
    });
    eprintln!(
        "[evidence] {kind}: after the clone stopped: control accepted; cancel -> {}",
        cancelled.get("status").unwrap_or(&cancelled)
    );
    assert!(
        !clone.join(format!("worker/tasks/{id}")).exists(),
        "the clone never held the Task"
    );
}
per_harness!(superseded_connection);
