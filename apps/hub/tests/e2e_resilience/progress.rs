//! Cross-process Progress, end to end: a controlled Harness writes complete step reports,
//! `myrlet progress` answers through the Worker's private control socket, and the Hub's
//! Round detail, derived `rounds` aggregate, and Global Snapshot expose the latest accepted
//! Round snapshot.
//!
//! The Harness is a local script that pauses between stages, so every assertion reads the Hub
//! while handling is still in progress. Progress never settles a Round or finishes a Task by
//! itself: the Task stays `running` until the Round settles.
//!
//! Each stage is triggered by `myrlet progress`, not waited for through the Worker's
//! low-frequency fallback poll, and the local receipt keeps "the Worker received this"
//! separate from "the Hub stored this" ([`worker-protocol.md`](../../../../docs/architecture/worker-protocol.md)).

use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};

use crate::fixtures::{
    clear_trust_gates, create_task, round_detail, rounds_page, show, show_status, summary_of,
};
use crate::harness::{
    binaries, cli, enroll_and_pair, online, poll, register_capability, run_cli_once, shutdown,
    spawn_daemon, start_hub, write_script, Cli, ADMIN_TOKEN, SHARED_BOUNDARY,
};

/// One done step, one still running step, and one deliberately skipped step.
const MIXED_STEPS: &str = r#"[{"index":1,"title":"Build","status":"done","detail":"compiled","estimateMin":10,"startedAtMs":1000,"endedAtMs":4000},{"index":2,"title":"Test","status":"running","estimateMin":5,"startedAtMs":4000},{"index":3,"title":"Review","status":"skipped","estimateMin":2}]"#;
const REVISED_STEPS: &str = r#"[{"index":1,"title":"Build","status":"done","detail":"compiled","estimateMin":10,"startedAtMs":1000,"endedAtMs":4000},{"index":2,"title":"Test","status":"running","estimateMin":8,"startedAtMs":4000},{"index":3,"title":"Review","status":"skipped","estimateMin":2}]"#;

/// The controlled simulated Harness: reads the bootstrap startup prompt, resolves the
/// Progress and Result paths through `myrlet context`, publishes one complete report per
/// stage, runs the documented `myrlet progress`, then waits for the test.
const HARNESS: &str = r#"#!/bin/sh
umask 077
dir="SIGNAL_DIR"
task=""
while IFS= read -r line; do
  case "$line" in
    'Run myrlet context '*) task="${line#Run myrlet context }"; task="${task%.}" ;;
  esac
done
context=""
progress=""
result=""
if [ -n "$task" ]; then
  context="$("$MYRLET_CLI" context "$task")"
  progress="$(printf '%s\n' "$context" | sed -n 's/^Progress file: //p' | head -n 1)"
  result="$(printf '%s\n' "$context" | sed -n 's/^Result file: //p' | head -n 1)"
fi
[ -n "$task" ] && [ -n "$progress" ] && [ -n "$result" ] || {
  echo "the Context did not name the Task, Progress file, and Result file" >&2
  exit 1
}
sync() {
  "$MYRLET_CLI" --json progress "$task" >"$dir/$1" 2>"$dir/$1.err"
}
wait_for() {
  deadline=$(( $(date +%s) + 30 ))
  while [ ! -f "$dir/$1" ]; do
    [ "$(date +%s)" -lt "$deadline" ] || { echo "timed out waiting for $1" >&2; exit 1; }
    sleep 0.05
  done
}

# Stage A: no Progress file yet. The sync is a local receipt with nothing to send.
sync sync-absent.json
touch "$dir/absent-done"
wait_for absent-continue

# Stage B: one complete report with mixed statuses and per-step estimates.
printf '%s\n' '{"progress":MIXED_STEPS}' >"$progress"
sync sync-mixed.json
touch "$dir/mixed-done"
wait_for mixed-continue

# Stage C: the same steps with a revised per-step estimate.
printf '%s\n' '{"progress":REVISED_STEPS}' >"$progress"
sync sync-zero.json
touch "$dir/zero-done"
wait_for zero-continue

# Stage D: an explicitly empty plan, valid after a non-empty report.
printf '{"progress":[]}\n' >"$progress"
sync sync-empty.json
touch "$dir/empty-done"
wait_for empty-continue

printf '# Progress e2e result\n' >"$result"
"$MYRLET_CLI" done "$task" >"$dir/done.json" 2>&1 || true
"#;

fn progress_yaml(hub_url: &str, script: &Path) -> String {
    format!(
        "hub: '{hub_url}'\n\
slots: 1\n\
capabilities: [shell]\n\
executors:\n  - kind: process\n    path: {script}\n",
        script = script.display()
    )
}

/// One `progress` reply the Harness captured, parsed with its stderr for diagnostics.
fn sync_reply(signals: &Path, name: &str) -> Value {
    let stdout = std::fs::read_to_string(signals.join(name)).unwrap_or_default();
    let stderr = std::fs::read_to_string(signals.join(format!("{name}.err"))).unwrap_or_default();
    serde_json::from_str(&stdout).unwrap_or_else(|error| {
        panic!("{name} is not a local reply ({error})\nstdout: {stdout}\nstderr: {stderr}")
    })
}

/// Hold the Harness at each stage until all projections have been checked.
fn await_stage(signals: &Path, done: &str) {
    poll(
        &format!("the Harness stage {done}"),
        Duration::from_secs(30),
        || signals.join(done).exists().then_some(()),
    );
}

fn release_stage(signals: &Path, next: &str) {
    std::fs::write(signals.join(next), b"continue\n").expect("release the Harness stage");
}

fn assert_receipt(reply: &Value, task: &str, hub_confirmed: bool) {
    assert_eq!(reply["operation"], "progress", "{reply}");
    assert_eq!(reply["taskId"], task, "{reply}");
    assert_eq!(
        reply["localReceipt"], true,
        "the Worker must acknowledge the local receipt: {reply}"
    );
    assert_eq!(
        reply["hubConfirmed"], hub_confirmed,
        "Hub confirmation must be reported honestly: {reply}"
    );
}

fn expected_rounds(observed: u32, settled: u32, completed: u64, known: u64) -> Value {
    json!({
        "observed": observed,
        "settled": settled,
        "completedSteps": completed,
        "knownSteps": known,
    })
}

/// The four derived count fields of a `rounds` aggregate, for comparison without the
/// timing or usage projections.
fn round_counts(rounds: &Value) -> Value {
    json!({
        "observed": rounds["observed"],
        "settled": rounds["settled"],
        "completedSteps": rounds["completedSteps"],
        "knownSteps": rounds["knownSteps"],
    })
}

/// The stored `rounds` aggregate from the Hub's Global Snapshot for one Task.
async fn snapshot_rounds(hub_url: &str, task: &str) -> Option<Value> {
    let response = reqwest::Client::new()
        .get(format!("{hub_url}/v1/snapshot"))
        .bearer_auth(ADMIN_TOKEN)
        .send()
        .await
        .expect("read the Global Snapshot");
    assert!(response.status().is_success(), "snapshot status");
    let snapshot: Value = response.json().await.expect("snapshot json");
    let rounds = snapshot["tasks"]
        .as_array()?
        .iter()
        .find(|candidate| candidate["id"] == task)?
        .get("rounds")?
        .clone();
    Some(round_counts(&rounds))
}

/// The full `progress` step array from the current Round detail.
fn detail_steps(cli: &Cli<'_>, task: &str) -> Option<Value> {
    round_detail(cli, task, 1).get("progress").cloned()
}

#[tokio::test]
async fn progress_sync_reports_complete_step_snapshots_through_the_worker() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    protocol::ensure_private_dir(&home).expect("create home");
    let signals = directory.path().join("signals");
    std::fs::create_dir_all(&signals).expect("create signal dir");
    let script = write_script(
        &directory.path().join("bin"),
        "progress_harness.sh",
        &HARNESS
            .replace("SIGNAL_DIR", &signals.display().to_string())
            .replace("MIXED_STEPS", MIXED_STEPS)
            .replace("REVISED_STEPS", REVISED_STEPS),
    );
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &home).await;
    let client = cli(&cli_bin, &home, &hub_url);
    let env_home = home.to_str().expect("utf-8 home").to_owned();
    register_capability(&client, "shell");

    enroll_and_pair(&client, &worker_bin, &home, &hub_url);
    protocol::write_private_file_atomic(
        &home.join("worker/worker.yaml"),
        progress_yaml(&hub_url, &script).as_bytes(),
    )
    .expect("write worker.yaml");
    run_cli_once(&cli_bin, &home, &["check", "config"]);
    let cli_path = cli_bin.to_str().expect("cli path").to_owned();
    let mut worker_guard = spawn_daemon(
        &worker_bin,
        &[
            ("MYRLET_HOME", env_home.as_str()),
            ("MYRLET_CLI", cli_path.as_str()),
            SHARED_BOUNDARY,
        ],
    );
    poll("worker online", Duration::from_secs(10), || online(&client));
    clear_trust_gates(&client);

    let task = create_task(&client, "progress-e2e", "Report steps", "shell");

    // Stage A: before the first report both projections are `null`, not an empty plan, and
    // the sync is honest that it sent nothing.
    await_stage(&signals, "absent-done");
    assert_receipt(&sync_reply(&signals, "sync-absent.json"), &task, false);
    let shown = poll("observed execution", Duration::from_secs(10), || {
        let shown = show(&client, &task);
        (show_status(&shown) == "running").then_some(shown)
    });
    assert_eq!(
        detail_steps(&client, &task),
        Some(Value::Null),
        "no accepted report means `null`, not `[]`: {shown}"
    );
    assert_eq!(
        summary_of(&client, &task)
            .expect("the Task summary")
            .get("rounds")
            .and_then(|rounds| rounds.get("knownSteps")),
        Some(&json!(0)),
        "an unreported Round has zero known steps"
    );
    assert_eq!(
        snapshot_rounds(&hub_url, &task).await,
        Some(expected_rounds(1, 0, 0, 0)),
        "the Snapshot derives the same absence"
    );

    // Stage B: a complete mixed report. The CLI confirms Hub storage, and both read
    // projections expose the same ordered steps and derived aggregate.
    release_stage(&signals, "absent-continue");
    await_stage(&signals, "mixed-done");
    assert_receipt(&sync_reply(&signals, "sync-mixed.json"), &task, true);
    let steps = detail_steps(&client, &task).expect("reported steps");
    let step_array = steps.as_array().expect("step array");
    assert_eq!(step_array.len(), 3);
    assert_eq!(step_array[0]["index"], 1);
    assert_eq!(step_array[0]["title"], "Build");
    assert_eq!(step_array[0]["status"], "done");
    assert_eq!(step_array[0]["estimateMin"], 10);
    assert_eq!(step_array[1]["status"], "running");
    assert_eq!(step_array[1]["estimateMin"], 5);
    assert_eq!(step_array[2]["status"], "skipped");
    assert_eq!(step_array[2]["estimateMin"], 2);
    // The Harness owns the actual timestamp; the Worker must preserve it exactly. A skipped
    // step never ran, so it has no actual completion.
    assert_eq!(
        step_array[0]["endedAtMs"], 4_000,
        "the Harness actual end is preserved"
    );
    assert_eq!(step_array[2]["status"], "skipped");
    assert!(step_array[2].get("endedAtMs").is_none());
    assert!(
        steps.to_string().find("estimatedRemainingMs").is_none(),
        "the removed whole-Task estimate is absent: {steps}"
    );
    let listed = summary_of(&client, &task).expect("the Task summary");
    assert!(
        listed.get("progress").is_none() && listed.get("progressSummary").is_none(),
        "a summary derives only the Round aggregate: {listed}"
    );
    assert_eq!(
        round_counts(&listed["rounds"]),
        expected_rounds(1, 0, 2, 3),
        "done and skipped both count as completed: {listed}"
    );
    assert_eq!(
        snapshot_rounds(&hub_url, &task).await,
        Some(expected_rounds(1, 0, 2, 3)),
        "the Global Snapshot derives the same aggregate"
    );
    // Progress is an observation: a live Harness has not finished anything yet.
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(
        show_status(&show(&client, &task)),
        "running",
        "Progress never settles the Round while the Harness is alive"
    );

    // Stage C: only the Test step's estimate changes. The Harness supplies the full snapshot,
    // so the already-done Build step retains its actual end and the revised estimate is exposed.
    release_stage(&signals, "mixed-continue");
    await_stage(&signals, "zero-done");
    assert_receipt(&sync_reply(&signals, "sync-zero.json"), &task, true);
    let revised = detail_steps(&client, &task).expect("revised steps");
    let revised_array = revised.as_array().expect("step array");
    assert_eq!(
        revised_array[0], step_array[0],
        "an estimate-only revision keeps the observed actual end"
    );
    assert_eq!(revised_array[1]["estimateMin"], 8);
    assert_eq!(revised_array[2], step_array[2]);
    assert_eq!(
        round_counts(&summary_of(&client, &task).expect("the Task summary")["rounds"]),
        expected_rounds(1, 0, 2, 3),
        "a step estimate revision does not add a whole-Task estimate"
    );
    assert_eq!(
        snapshot_rounds(&hub_url, &task).await,
        Some(expected_rounds(1, 0, 2, 3)),
        "the Snapshot exposes the same counts"
    );
    assert_eq!(show_status(&show(&client, &task)), "running");

    // Stage D: an explicitly empty plan is valid after a non-empty report. The Round detail
    // becomes `[]` and the aggregate counts zero steps.
    release_stage(&signals, "zero-continue");
    await_stage(&signals, "empty-done");
    assert_receipt(&sync_reply(&signals, "sync-empty.json"), &task, true);
    assert_eq!(
        detail_steps(&client, &task),
        Some(json!([])),
        "an explicit empty plan is `[]`, never `null`"
    );
    assert_eq!(
        round_counts(&summary_of(&client, &task).expect("the Task summary")["rounds"]),
        expected_rounds(1, 0, 0, 0),
        "an empty plan has zero counts"
    );
    assert_eq!(
        snapshot_rounds(&hub_url, &task).await,
        Some(expected_rounds(1, 0, 0, 0)),
        "the Snapshot derives the empty plan"
    );

    release_stage(&signals, "empty-continue");
    // The Harness exits; only then does the Worker observe end of handling, settle the Round,
    // and finish.
    poll("the Task to finish", Duration::from_secs(20), || {
        (show_status(&show(&client, &task)) == "finished").then_some(())
    });
    assert_eq!(
        detail_steps(&client, &task),
        Some(json!([])),
        "settlement leaves the latest accepted snapshot intact"
    );
    assert_eq!(
        rounds_page(&client, &task)["rounds"][0]["reason"],
        "idle",
        "an auto Task settles idle then closes"
    );

    shutdown(&mut worker_guard.0, "worker");
    shutdown(&mut hub_guard.0, "hub");
}
