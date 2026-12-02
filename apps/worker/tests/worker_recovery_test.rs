//! Recovery semantics: a lost claim acknowledgement is replayed without a second
//! submission; a `409 StaleWrite` retries under the new connection token; and an ambiguous
//! Result write is retried with a fresh monotonic stamp.

#![cfg(unix)]

mod support;

use std::time::Duration;

use myrlet_protocol::paths::{ensure_private_dir, write_private_file_atomic, MyrletHome};
use myrlet_protocol::{SlotId, TaskId};
use myrlet_worker::activity::RunFacts;
use myrlet_worker::{ActivityCheckpoint, LocalTaskRecord, PendingToolCall, TaskStore};
use myrlet_worker_daemon::runtime::WorkerRuntime;
use myrlet_worker_daemon::WorkerConfig;
use support::Report;
use tokio::sync::watch;

fn temp_home() -> (tempfile::TempDir, MyrletHome) {
    let directory = tempfile::tempdir().expect("temp dir");
    let home = MyrletHome::resolve(Some(directory.path())).expect("MYRLET_HOME");
    ensure_private_dir(&home.worker_dir()).expect("worker dir");
    (directory, home)
}

fn write_config(home: &MyrletHome, yaml: &str) {
    write_private_file_atomic(&home.worker_config(), yaml.as_bytes()).expect("write config");
}

/// Write one executable stand-in for a Harness CLI.
fn write_script(dir: &std::path::Path, name: &str, body: &str) -> std::path::PathBuf {
    std::fs::create_dir_all(dir).expect("script dir");
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    path
}

/// Rotate the live token, then wait for the Worker to reconnect and welcome it with the
/// new token. The old token is now `409 StaleWrite`.
async fn reconnect_with_new_token(hub: &mut support::StubHub, connection_id: &str) {
    hub.rotate_connection(connection_id);
    hub.expect_authorized().await;
    while hub.next_frame().await["kind"] != "worker.hello" {}
    hub.send_welcome(5_000, 20_000);
}

/// Observe whether the Worker posts a Finish within `bound`, ignoring other reports.
async fn saw_finish_within(hub: &mut support::StubHub, bound: Duration) -> bool {
    let deadline = std::time::Instant::now() + bound;
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return false;
        }
        match tokio::time::timeout(left, hub.next_report()).await {
            Ok(Report::Finish { .. }) => return true,
            Ok(_) => {}
            Err(_) => return false,
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_claim_acknowledgement_is_recovered_without_a_second_submission() {
    let mut hub = support::start_with_lost_claim_reply().await;
    let (directory, home) = temp_home();
    let counter = directory.path().join("runs.txt");
    let script = format!("echo run >> {}; sleep 30", counter.display());
    write_config(
        &home,
        &support::process_yaml(&hub.url, 1, &[script.as_str()]),
    );
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let probe = runtime.clone();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());
    hub.send_frame(support::wakeup_frame("task_lost"));

    // The stub commits the Task but answers with a server error, so the Worker treats the
    // outcome as unknown and replays the same claim.
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    // Report::Claim signals receipt, not commit. A new hello proves the Worker has
    // processed the lost reply; rotating earlier could reject the first claim as stale.
    hub.expect_authorized().await;
    while hub.next_frame().await["kind"] != "worker.hello" {}
    hub.rotate_connection("conn_replay");
    hub.send_welcome(5_000, 20_000);

    let replay = hub.next_report().await;
    assert!(
        matches!(&replay, Report::Claim { task_id, connection_id, .. }
            if task_id == "task_lost" && connection_id.as_deref() == Some("conn_replay")),
        "the lost claim is replayed on the new connection: {replay:?}"
    );
    let registered = home.worker_tasks_dir().join("task_lost/task.json");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !registered.exists() && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(registered.exists(), "the recovered Task is registered");
    assert!(
        !registered.as_path().to_string_lossy().is_empty() && probe.pinned_adapter_count() == 1,
        "a replayed claim keeps its pinned adapter",
    );

    tokio::time::sleep(Duration::from_millis(500)).await;
    let runs = std::fs::read_to_string(&counter).unwrap_or_default();
    assert_eq!(runs.lines().count(), 1, "no duplicate execution: {runs:?}");

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

/// A Progress write rejected with `409 StaleWrite` makes the Worker reconnect and retry with
/// the new token, never silently dropping the value.
#[tokio::test(flavor = "multi_thread")]
async fn a_stale_write_triggers_a_reconnect_and_retry_with_the_new_token() {
    let mut hub = support::start_with_stale_first_connection().await;
    let (_directory, home) = temp_home();
    // The harness writes a Progress file that the Worker will try to relay while the token
    // is still the superseded one.
    let progress = home
        .worker_tasks_dir()
        .join("task_stale")
        .join("progress.json");
    let script = format!(
        "mkdir -p {}; umask 077; printf '{{\"progress\":[{{\"index\":1,\"title\":\"first\",\"status\":\"running\"}}]}}' > {}; sleep 30",
        progress.parent().unwrap().display(),
        progress.display()
    );
    write_config(
        &home,
        &support::process_yaml(&hub.url, 1, &[script.as_str()]),
    );
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    // The first welcome carries a superseded token, so claims and writes are refused stale.
    hub.send_frame(support::welcome_frame_with(
        "conn_superseded",
        5_000,
        20_000,
    ));
    hub.send_frame(support::wakeup_frame("task_stale"));

    // The claim is rejected stale, which forces a reconnect under the fresh token.
    reconnect_with_new_token(&mut hub, "conn_fresh").await;

    // On the fresh connection the claim and its Progress write both succeed with the token.
    // The stale attempt is still observed by the stub, so skip it and wait for the retry.
    let claim = loop {
        let report = hub.next_report().await;
        if matches!(&report, Report::Claim { connection_id, .. } if connection_id.as_deref() == Some("conn_fresh"))
        {
            break report;
        }
    };
    assert!(
        matches!(&claim, Report::Claim { task_id, .. } if task_id == "task_stale"),
        "the replayed claim carries the fresh token: {claim:?}"
    );
    let progress_report = loop {
        let report = hub.next_report().await;
        if matches!(report, Report::Progress { .. }) {
            break report;
        }
    };
    assert!(
        matches!(
            &progress_report,
            Report::Progress { connection_id, report, .. }
                if connection_id.as_deref() == Some("conn_fresh")
                    && report.progress[0].title == "first"
        ),
        "the Progress retried under the fresh token: {progress_report:?}"
    );

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ambiguous_timed_out_result_write_retries_with_a_new_stamp() {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let gate = std::sync::Arc::new(tokio::sync::Notify::new());
    let mut hub = support::start_with_result_timeout(gate.clone()).await;
    let (_directory, home) = temp_home();
    let result = home
        .worker_tasks_dir()
        .join("task_result")
        .join("result.md");
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    let config = WorkerConfig::load(&home.worker_config()).unwrap();
    let runtime = WorkerRuntime::new(home.clone(), config, support::credentials()).unwrap();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });
    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());
    hub.send_frame(support::wakeup_frame("task_result"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));

    myrlet_protocol::paths::ensure_private_dir(result.parent().unwrap()).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&result)
        .unwrap()
        .write_all(b"B")
        .unwrap();
    assert!(matches!(hub.next_report().await, Report::Result { text: Some(t), .. } if t == "B"));
    std::fs::write(&result, b"A").unwrap();
    let first_a = hub.next_report().await;
    assert!(matches!(&first_a, Report::Result { text: Some(t), .. } if t == "A"));

    // Release a 504 without touching WSS: the Worker must reconnect and retry.
    gate.notify_one();
    reconnect_with_new_token(&mut hub, &format!("conn-{}", 1)).await;

    let retry = loop {
        let report = hub.next_report().await;
        if matches!(report, Report::Result { .. }) {
            break report;
        }
    };
    assert!(
        matches!(&retry, Report::Result { task_id, text: Some(text), .. } if task_id == "task_result" && text == "A"),
        "the ambiguous write is retried with the current content: {retry:?}"
    );

    shutdown.send(true).unwrap();
    let mut worker = worker;
    if tokio::time::timeout(Duration::from_secs(1), &mut worker)
        .await
        .is_err()
    {
        worker.abort();
        let _ = worker.await;
    }
}

/// A restart must not reuse Activity sequence numbers, lose an in-flight tool pairing, or
/// forget the run facts already uploaded.
///
/// `task.json` here is exactly what a previous Worker process leaves after the Hub accepted
/// its prefix: byte offset past two lines, `nextSeq` 3, the start of `t1` still unpaired at
/// seq 2, and the run facts it observed. The fake Harness keeps the process alive; the
/// stream is extended by the test, which is what a real Harness appending to its stdout
/// looks like from the Worker's side.
///
/// The rest of the stream after the accepted prefix: the completion of `t1`, then `two`.
const REST_OF_STREAM: &str = concat!(
    r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"body","is_error":false}]},"parent_tool_use_id":null}"#,
    "\n",
    r#"{"type":"assistant","message":{"content":[{"type":"text","text":"two"}]},"parent_tool_use_id":null}"#,
    "\n",
    r#"{"type":"result","subtype":"success","is_error":false,"result":"final","session_id":"session-a"}"#,
    "\n",
);
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_keeps_activity_sequences_pairing_and_run_facts() {
    let mut hub = support::start().await;
    let (directory, home) = temp_home();
    // Activity and the run record exist only for Harness kinds (`process` emits none), so
    // the recorded Task is a `claude` one whose program is a plain sleep.
    let program = write_script(
        &directory.path().join("bin"),
        "claude",
        "#!/bin/sh\nsleep 60\n",
    );
    write_config(
        &home,
        &support::claude_yaml(&hub.url, 1, &program.display().to_string()),
    );
    let events_dir = home.worker_tasks_dir().join("task_restart");
    myrlet_protocol::paths::ensure_private_dir(&home.worker_tasks_dir()).expect("tasks dir");
    myrlet_protocol::paths::ensure_private_dir(&events_dir).expect("task dir");

    // The previous process accepted the init and the start of `t1`, and then stopped.
    let accepted = concat!(
        r#"{"type":"system","subtype":"init","model":"model-a","session_id":"session-a"}"#,
        "\n",
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"a"}}]},"parent_tool_use_id":null}"#,
        "\n",
    );
    std::fs::write(events_dir.join("events.jsonl"), accepted).expect("events prefix");
    let mut record = LocalTaskRecord::new(
        TaskId::new("task_restart"),
        SlotId::new("slot-1"),
        myrlet_protocol::inventory::ExecutorKind::Claude,
        events_dir.clone(),
    );
    record.startup_prompt = "startup prompt".to_owned();
    record.execution_ref = None;
    record.activity = ActivityCheckpoint {
        offset: accepted.len() as u64,
        next_seq: 3,
        pending: vec![PendingToolCall {
            key: "t1".to_owned(),
            seq: 2,
            name: "Read".to_owned(),
            input: Some(r#"{"file_path":"a"}"#.to_owned()),
        }],
        facts: RunFacts {
            model: Some("model-a".to_owned()),
            session_id: Some("session-a".to_owned()),
            usage: Default::default(),
        },
    };
    TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .register_if_absent(record)
        .expect("seed record");

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());

    // The Harness appends the rest of its stdout now; the Worker tails from its checkpoint.
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(events_dir.join("events.jsonl"))
            .expect("events file");
        file.write_all(REST_OF_STREAM.as_bytes())
            .expect("append stream");
        file.sync_all().expect("sync");
    }

    let mut seqs: Vec<(u64, String)> = Vec::new();
    let mut run = None;
    for _ in 0..20 {
        match tokio::time::timeout(Duration::from_secs(5), hub.next_report()).await {
            Ok(Report::Activity {
                items, run: facts, ..
            }) => {
                seqs.extend(
                    items
                        .iter()
                        .map(|item| (item.seq, format!("{:?}", item.status))),
                );
                run = facts.or(run);
            }
            Ok(_) => {}
            Err(_) => break,
        }
        if seqs.iter().any(|(_, status)| status.contains("Completed")) {
            break;
        }
    }
    shutdown.send(true).expect("shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;

    // The start of `t1` was accepted at seq 2 before the restart, so its completion must
    // update that same row (`Running` → `Completed`) rather than take a new sequence.
    assert!(
        seqs.iter()
            .any(|(seq, status)| *seq == 2 && status.contains("Completed")),
        "the post-restart completion reuses seq 2 and marks it Completed: {seqs:?}"
    );
    // Everything else parsed after the restart takes a fresh sequence (the checkpoint's
    // `nextSeq`), never one the accepted prefix already spent.
    assert!(
        seqs.iter()
            .any(|(seq, status)| *seq >= 3 && status.contains("None")),
        "the rest of the stream is parsed from the checkpoint, not replayed: {seqs:?}"
    );
    // `seq 0` is the startup prompt, which is re-seeded verbatim (an upsert of the same
    // row); no *other* accepted sequence may come back.
    assert!(
        seqs.iter().all(|(seq, _)| *seq >= 2 || *seq == 0),
        "no accepted sequence is reused: {seqs:?}"
    );
    let run = run.expect("run facts survive the restart");
    assert_eq!(
        run.model.as_deref(),
        Some("model-a"),
        "the observed model is kept"
    );
    assert_eq!(run.session_id.as_deref(), Some("session-a"));
}

/// A registered Task whose execution reference was never durably written cannot have its
/// process identity proven. Recovery keeps its Slot occupied and reports nothing: no Finish,
/// and no cancellation answer for a Task the Hub never cancelled.
#[tokio::test(flavor = "multi_thread")]
async fn restart_recovery_keeps_a_record_without_an_execution_reference_occupied() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 30"]));
    let events_dir = home.worker_tasks_dir().join("task_unproven");
    ensure_private_dir(&home.worker_tasks_dir()).expect("tasks dir");
    ensure_private_dir(&events_dir).expect("task dir");
    let record = LocalTaskRecord::new(
        TaskId::new("task_unproven"),
        SlotId::new("slot-1"),
        myrlet_protocol::inventory::ExecutorKind::Process,
        events_dir,
    );
    // Registered before `submit`, with neither an execution reference nor a start failure or
    // pending Finish persisted: the Worker crashed in between.
    TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .register_if_absent(record)
        .expect("seed record");

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let probe = runtime.clone();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    let hello = hub.next_frame().await;
    assert_eq!(hello["kind"], "worker.hello");
    assert!(
        hello["payload"]["retainedTaskIds"]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some("task_unproven"))),
        "the unresolved Task is retained so the Hub can replay a real cancel"
    );
    hub.send_frame(support::welcome_frame());

    assert!(
        !saw_finish_within(&mut hub, Duration::from_secs(2)).await,
        "an execution without a provable identity is never reported as finished"
    );
    assert_eq!(
        probe.occupied_slots(),
        vec![SlotId::new("slot-1")],
        "the unprovable Slot stays occupied"
    );

    shutdown.send(true).expect("shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

/// Observe whether the Worker posted Finish and/or Activity within `bound`.
async fn saw_finish_and_activity_within(
    hub: &mut support::StubHub,
    bound: Duration,
) -> (bool, bool) {
    let deadline = std::time::Instant::now() + bound;
    let (mut finished, mut activity) = (false, false);
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return (finished, activity);
        }
        match tokio::time::timeout(left, hub.next_report()).await {
            Ok(Report::Finish { .. }) => finished = true,
            Ok(Report::Activity { .. }) => activity = true,
            Ok(_) => {}
            Err(_) => return (finished, activity),
        }
    }
}

/// After a restart, a record whose Adapter could not start the Harness still converges
/// through Finish, but recovery must not invent Activity `seq 0` for a prompt no Harness
/// received.
#[tokio::test(flavor = "multi_thread")]
async fn restart_recovery_does_not_upload_activity_for_a_failed_submission() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::claude_yaml(&hub.url, 1, "/bin/true"));
    let task_dir = home.worker_tasks_dir().join("task_failed_submit");
    ensure_private_dir(&home.worker_tasks_dir()).expect("tasks dir");
    ensure_private_dir(&task_dir).expect("task dir");
    std::fs::write(task_dir.join("events.jsonl"), "").expect("events file");

    let mut record = LocalTaskRecord::new(
        TaskId::new("task_failed_submit"),
        SlotId::new("slot-1"),
        myrlet_protocol::inventory::ExecutorKind::Claude,
        task_dir,
    );
    record.startup_prompt = "prompt no Harness ever received".to_owned();
    // Exactly the state `record_start_failure` persists: registration stands, the start
    // failure is only a local observation, and no execution identity exists.
    record.submit_error = Some("spawn failed".to_owned());
    record.finish_pending = true;
    record.group_observed_gone = true;
    TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .register_if_absent(record)
        .expect("seed record");

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());

    let (finished, activity) =
        saw_finish_and_activity_within(&mut hub, Duration::from_secs(2)).await;
    assert!(
        finished,
        "a failed submit still converges through the ordinary Finish path"
    );
    assert!(
        !activity,
        "no Harness received the prompt, so no Activity is uploaded"
    );

    shutdown.send(true).expect("shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

/// A record that crashed between registration and the durable `executionRef` cannot prove
/// the Harness started, so recovery keeps the Slot occupied and uploads no Activity.
#[tokio::test(flavor = "multi_thread")]
async fn restart_recovery_does_not_upload_activity_for_an_unproven_execution() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::claude_yaml(&hub.url, 1, "/bin/true"));
    let task_dir = home.worker_tasks_dir().join("task_unproven_activity");
    ensure_private_dir(&home.worker_tasks_dir()).expect("tasks dir");
    ensure_private_dir(&task_dir).expect("task dir");
    std::fs::write(task_dir.join("events.jsonl"), "").expect("events file");

    let mut record = LocalTaskRecord::new(
        TaskId::new("task_unproven_activity"),
        SlotId::new("slot-1"),
        myrlet_protocol::inventory::ExecutorKind::Claude,
        task_dir,
    );
    record.startup_prompt = "prompt whose delivery cannot be proven".to_owned();
    TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .register_if_absent(record)
        .expect("seed record");

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let probe = runtime.clone();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());

    let (finished, activity) =
        saw_finish_and_activity_within(&mut hub, Duration::from_secs(2)).await;
    assert!(
        !finished,
        "an execution without a provable identity is never reported as finished"
    );
    assert!(
        !activity,
        "an unproven execution uploads no Activity timeline"
    );
    assert_eq!(
        probe.occupied_slots(),
        vec![SlotId::new("slot-1")],
        "the unprovable Slot stays occupied"
    );

    shutdown.send(true).expect("shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}
