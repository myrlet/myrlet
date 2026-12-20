//! Recovery semantics: a lost claim acknowledgement is replayed without a second
//! submission; a `409 StaleWrite` retries under the new connection token; and a retryable
//! ambiguous Result write replays its durable intent without dropping the live session.
#![cfg(unix)]

use crate::support;

use std::time::Duration;

use execution::RunFacts;
use execution::WorkerConfig;
use execution::{ActivityCheckpoint, LocalTaskRecord, PendingCorrelation, TaskStore};
use protocol::ensure_private_dir;
use protocol::{SlotId, TaskId};
use support::{temp_home, write_config, write_script, Report};
use tokio::sync::watch;
use worker::runtime::WorkerRuntime;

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
            Ok(Report::Lifecycle {
                event: protocol::LifecycleEvent::Finish,
                ..
            }) => return true,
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
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("VJ00NS92RD6W9TSS"));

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
            if task_id == "VJ00NS92RD6W9TSS" && connection_id.as_deref() == Some("conn_replay")),
        "the lost claim is replayed on the new connection: {replay:?}"
    );
    let registered = home.worker_tasks_dir().join("VJ00NS92RD6W9TSS/task.json");
    assert!(
        support::eventually(|| registered.exists(), Duration::from_secs(5)).await,
        "the recovered Task is registered"
    );

    tokio::time::sleep(Duration::from_millis(500)).await;
    let runs = std::fs::read_to_string(&counter).unwrap_or_default();
    assert_eq!(runs.lines().count(), 1, "no duplicate execution: {runs:?}");

    support::stop_worker(worker, shutdown).await;
}

/// A Progress write rejected with `409 StaleWrite` makes the Worker reconnect and retry with
/// the new token, never silently dropping the value.
#[tokio::test(flavor = "multi_thread")]
async fn a_stale_write_triggers_a_reconnect_and_retry_with_the_new_token() {
    let mut hub = support::start_with_stale_first_connection().await;
    let (_directory, home) = temp_home();
    // The harness writes a Progress file that the Worker will try to relay while the token
    // is still the superseded one. Progress is Round-local under the versioned layout.
    let progress = home
        .worker_tasks_dir()
        .join("C7Z53M9WYRYB2GWT")
        .join("rounds/1/progress.json");
    let script = format!(
        "umask 077; mkdir -p {}; printf '{{\"progress\":[{{\"index\":1,\"title\":\"first\",\"status\":\"running\",\"estimateMin\":1}}]}}' > {}; sleep 30",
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
    hub.send_frame(support::wakeup_frame("C7Z53M9WYRYB2GWT"));

    // Observe the stale attempt before rotating anything. The stub's current token is already
    // conn_fresh, so this request must be rejected regardless of scheduling.
    let stale_claim = hub.next_report().await;
    assert!(
        matches!(
            &stale_claim,
            Report::Claim { task_id, connection_id, .. }
                if task_id == "C7Z53M9WYRYB2GWT"
                    && connection_id.as_deref() == Some("conn_superseded")
        ),
        "the first claim uses the superseded token: {stale_claim:?}"
    );

    // The stale response forces a reconnect under the fresh token.
    reconnect_with_new_token(&mut hub, "conn_fresh").await;

    // On the fresh connection the claim and its Progress write both succeed with the token.
    let claim = hub.next_report().await;
    assert!(
        matches!(&claim, Report::Claim { task_id, .. } if task_id == "C7Z53M9WYRYB2GWT"),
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

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ambiguous_timed_out_result_write_replays_without_dropping_the_session() {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let gate = std::sync::Arc::new(tokio::sync::Notify::new());
    let mut hub = support::start_with_result_timeout(gate.clone()).await;
    let (_directory, home) = temp_home();
    let result = home
        .worker_tasks_dir()
        .join("2RBH2BPNT2FDEEFP")
        .join("result.md");
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    let config = WorkerConfig::load(&home.worker_config()).unwrap();
    let runtime = WorkerRuntime::new(home.clone(), config, support::credentials()).unwrap();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });
    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("2RBH2BPNT2FDEEFP"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    // The serialized driver publishes the opening Begin after actual startup; consume it so
    // the Result intents below are matched in order.
    assert!(matches!(
        hub.next_report().await,
        Report::Lifecycle {
            event: protocol::LifecycleEvent::Begin {
                round_number: 1,
                ..
            },
            ..
        }
    ));

    protocol::ensure_private_dir(result.parent().unwrap()).unwrap();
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

    // Release a 504 without touching WSS. A 504 is retryable, so the control socket stays up
    // and the durable intent replays on the next Result poll under the same connection token.
    gate.notify_one();

    let retry = loop {
        match tokio::time::timeout(Duration::from_secs(10), hub.next_report()).await {
            Ok(report @ Report::Result { .. }) => break report,
            Ok(_) => continue,
            Err(_) => panic!("the timed-out Result intent was never replayed"),
        }
    };
    assert!(
        matches!(
            &retry,
            Report::Result { task_id, text: Some(text), connection_id, .. }
                if task_id == "2RBH2BPNT2FDEEFP"
                    && text == "A"
                    && connection_id.as_deref() == Some(support::CONNECTION_ID)
        ),
        "the ambiguous write is retried on the live session: {retry:?}"
    );

    support::stop_worker(worker, shutdown).await;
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
/// The lifecycle status of a typed Activity item, for compact test assertions.
fn status_label(item: &protocol::ActivityItem) -> String {
    use protocol::ActivityData;
    let status = match &item.data {
        ActivityData::Message(data) => Some(data.status),
        ActivityData::Reasoning(data) => Some(data.status),
        ActivityData::ToolCall(data) => Some(data.status),
        ActivityData::BackgroundTask(data) => Some(data.status),
        _ => None,
    };
    status.map_or_else(|| "None".to_owned(), |status| format!("{status:?}"))
}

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
    let events_dir = home.worker_tasks_dir().join("EBG07C41Z7BN7X9J");
    protocol::ensure_private_dir(&home.worker_tasks_dir()).expect("tasks dir");
    protocol::ensure_private_dir(&events_dir).expect("task dir");

    // The previous process accepted the init and the start of `t1`, and then stopped.
    let accepted = concat!(
        r#"{"type":"system","subtype":"init","model":"model-a","session_id":"session-a"}"#,
        "\n",
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"a"}}]},"parent_tool_use_id":null}"#,
        "\n",
    );
    std::fs::write(events_dir.join("events.jsonl"), accepted).expect("events prefix");
    let mut record = LocalTaskRecord::new(
        TaskId::new("EBG07C41Z7BN7X9J").unwrap(),
        SlotId::new("slot-1"),
        protocol::ExecutorKind::Claude,
        events_dir.clone(),
    );
    record.execution_ref = None;
    // Durable lifecycle observations: Round 1 settled and Round 2 opened. The boundary
    // offsets live in task.json, independently of whether Activity checkpointed.
    record.rounds.push(execution::LocalRound {
        number: 1,
        started_at_ms: 1,
        ended_at_ms: Some(2),
        start_offset: Some(0),
        end_offset: Some(accepted.len() as u64),
        request_id: None,
        result_text: None,
        usage: None,
        tool_duration_ms: None,
        tool_call_count: None,
        tool_error_count: None,
        tool_observed_at_ms: None,
        result_pending: false,
        usage_pending: false,
        tool_pending: false,
    });
    record.rounds.push(execution::LocalRound {
        number: 2,
        started_at_ms: 3,
        ended_at_ms: None,
        start_offset: Some(accepted.len() as u64),
        end_offset: None,
        request_id: None,
        result_text: None,
        usage: None,
        tool_duration_ms: None,
        tool_call_count: None,
        tool_error_count: None,
        tool_observed_at_ms: None,
        result_pending: false,
        usage_pending: false,
        tool_pending: false,
    });
    // The last Activity checkpoint happened before Round 1 settled and Round 2 began, so its
    // collector snapshot still has Round 1 open (no end offset) and no Round 2 collector.
    let checkpoint = ActivityCheckpoint {
        offset: accepted.len() as u64,
        next_seq: 3,
        pending: vec![PendingCorrelation {
            key: "tool:t1".to_owned(),
            item: protocol::ActivityItem {
                seq: 2,
                data: protocol::ActivityData::ToolCall(protocol::ToolCallData {
                    status: protocol::ActivityStatus::Running,
                    duration_ms: None,
                    is_error: None,
                    progress: None,
                    name: "Read".to_owned(),
                    category: None,
                    input: Some(serde_json::json!({"file_path": "a"})),
                    output: None,
                    truncated: None,
                    original_bytes: None,
                }),
                round_number: Some(1),
                source_type: Some("tool_use".to_owned()),
                source_subtype: Some("Read".to_owned()),
                source_id: Some("t1".to_owned()),
                parent_seq: None,
                timestamp_ms: None,
                received_at_ms: None,
            },
        }],
        terminal: Vec::new(),
        facts: RunFacts {
            turn_id: None,
            model: Some("model-a".to_owned()),
            session_id: Some("session-a".to_owned()),
            end_outcome: None,
        },
        parser_state: None,
        rounds: vec![execution::ActivityRoundCollector {
            task_id: TaskId::new("EBG07C41Z7BN7X9J").unwrap(),
            round_number: 1,
            start_offset: 0,
            end_offset: None,
        }],
        tool_metrics: Vec::new(),
        incomplete_tool_rounds: Vec::new(),
        tool_metrics_tracked: true,
    };
    execution::save_activity_checkpoint(&events_dir.join("activity.json"), &checkpoint)
        .expect("activity checkpoint");
    TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .register_if_absent(record)
        .expect("seed record");

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.complete_handshake().await;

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
    let mut rounds: Vec<(u64, Option<u32>)> = Vec::new();
    let mut tool = None;
    let mut run = None;
    for _ in 0..20 {
        match tokio::time::timeout(Duration::from_secs(5), hub.next_report()).await {
            Ok(Report::Activity {
                items, run: facts, ..
            }) => {
                seqs.extend(items.iter().map(|item| (item.seq, status_label(item))));
                rounds.extend(items.iter().map(|item| (item.seq, item.round_number)));
                if let Some(item) = items.iter().find(|item| item.seq == 2) {
                    if let protocol::ActivityData::ToolCall(data) = &item.data {
                        if data.status == protocol::ActivityStatus::Completed {
                            tool = Some(data.clone());
                        }
                    }
                }
                run = facts.or(run);
            }
            Ok(_) => {}
            Err(_) => break,
        }
        if seqs.iter().any(|(_, status)| status.contains("Completed")) {
            break;
        }
    }
    support::stop_worker(worker, shutdown).await;

    // The start of `t1` was accepted at seq 1 before the restart, so its completion must
    // update that same row (`Running` → `Completed`) rather than take a new sequence.
    assert!(
        seqs.iter()
            .any(|(seq, status)| *seq == 2 && status.contains("Completed")),
        "the post-restart completion reuses seq 2 and marks it Completed: {seqs:?}"
    );
    assert!(
        rounds
            .iter()
            .any(|(seq, round)| *seq == 2 && *round == Some(1)),
        "the restarted item keeps its checkpointed Round attribution: {rounds:?}"
    );
    let tool = tool.expect("the post-restart completion carries the tool payload");
    assert_eq!(tool.name, "Read");
    assert_eq!(tool.input, Some(serde_json::json!({"file_path": "a"})));
    assert_eq!(tool.output.as_deref(), Some("body"));
    assert!(
        rounds
            .iter()
            .any(|(seq, round)| *seq == 3 && *round == Some(2)),
        "recovery closes Round 1 and opens Round 2 from durable lifecycle offsets even when \
         Activity checkpointed before the boundary changes: {rounds:?}"
    );
    // Everything else parsed after the restart takes a fresh sequence (the checkpoint's
    // `nextSeq`), never one the accepted prefix already spent.
    assert!(
        seqs.iter()
            .any(|(seq, status)| *seq >= 3 && status.contains("Completed")),
        "the rest of the stream is parsed from the checkpoint, not replayed: {seqs:?}"
    );
    // The accepted prefix is never re-parsed: only the paired completion at its accepted
    // sequence and genuinely new items may be uploaded.
    assert!(
        seqs.iter().all(|(seq, _)| *seq >= 2),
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

/// Closing a recovered open Round publishes its durable end boundary to Activity, so the
/// completed tool calls observed in that Round still reach the Hub's Round metrics.
#[tokio::test(flavor = "multi_thread")]
async fn recovery_closes_the_activity_collector_and_reports_round_tool_metrics() {
    const TASK: &str = "A2B3C4D5E6F7G8H9";
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::claude_yaml(&hub.url, 1, "/bin/true"));
    let task_dir = home.worker_tasks_dir().join(TASK);
    ensure_private_dir(&home.worker_tasks_dir()).expect("tasks dir");
    ensure_private_dir(&task_dir).expect("task dir");
    let events = [
        r#"{"type":"system","subtype":"init","model":"model-a","session_id":"session-a"}"#
            .to_owned(),
        r#"{"type":"assistant","timestamp":"2026-12-19T12:00:00Z","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"true"}}]},"parent_tool_use_id":null}"#
            .to_owned(),
        r#"{"type":"user","timestamp":"2026-12-19T12:00:01Z","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":false,"content":"ok"}]},"parent_tool_use_id":null}"#
            .to_owned(),
    ]
    .join("\n")
        + "\n";
    std::fs::write(task_dir.join("events.jsonl"), &events).expect("events");

    let mut record = LocalTaskRecord::new(
        TaskId::new(TASK).unwrap(),
        SlotId::new("slot-1"),
        protocol::ExecutorKind::Claude,
        task_dir,
    );
    record.started_at_ms = Some(1);
    record.mark_finish_pending();
    record.group_observed_gone = true;
    record.rounds.push(execution::LocalRound {
        number: 1,
        started_at_ms: 1,
        ended_at_ms: None,
        start_offset: Some(0),
        end_offset: None,
        request_id: None,
        result_text: None,
        usage: None,
        tool_duration_ms: None,
        tool_call_count: None,
        tool_error_count: None,
        tool_observed_at_ms: None,
        result_pending: false,
        usage_pending: false,
        tool_pending: false,
    });
    TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .register_if_absent(record)
        .expect("seed record");

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });
    hub.complete_handshake().await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut metrics = None;
    let mut finished = false;
    while !(finished && metrics.is_some()) && tokio::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, hub.next_report()).await {
            Ok(Report::RoundResult {
                task_id,
                tool_duration_ms,
                tool_call_count,
                tool_error_count,
                ..
            }) if task_id == TASK && tool_call_count.is_some() => {
                metrics = Some((tool_duration_ms, tool_call_count, tool_error_count));
            }
            Ok(Report::Lifecycle {
                task_id,
                event: protocol::LifecycleEvent::Finish,
                ..
            }) if task_id == TASK => finished = true,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert!(finished, "the recovered Task converges Finish");
    assert_eq!(
        metrics,
        Some((Some(1_000), Some(1), Some(0))),
        "the recovered open Round closed its collector and reported tool metrics"
    );

    support::stop_worker(worker, shutdown).await;
}

/// A registered Task whose execution reference was never durably written cannot have its
/// process identity proven. Recovery keeps its Slot occupied and reports nothing: no Finish,
/// and no cancellation answer for a Task the Hub never cancelled.
#[tokio::test(flavor = "multi_thread")]
async fn restart_recovery_keeps_a_record_without_an_execution_reference_occupied() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 30"]));
    let events_dir = home.worker_tasks_dir().join("8CBKERDDK0E1S92X");
    ensure_private_dir(&home.worker_tasks_dir()).expect("tasks dir");
    ensure_private_dir(&events_dir).expect("task dir");
    let record = LocalTaskRecord::new(
        TaskId::new("8CBKERDDK0E1S92X").unwrap(),
        SlotId::new("slot-1"),
        protocol::ExecutorKind::Process,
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
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    let hello = hub.next_frame().await;
    assert_eq!(hello["kind"], "worker.hello");
    assert!(
        hello["payload"]["retainedTaskIds"]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some("8CBKERDDK0E1S92X"))),
        "the unresolved Task is retained so the Hub can replay a real cancel"
    );
    hub.send_frame(support::welcome_frame());

    assert!(
        !saw_finish_within(&mut hub, Duration::from_secs(2)).await,
        "an execution without a provable identity is never reported as finished"
    );
    assert_eq!(
        support::occupied_slots(&home),
        vec![SlotId::new("slot-1")],
        "the unprovable Slot stays occupied"
    );

    support::stop_worker(worker, shutdown).await;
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
            Ok(Report::Lifecycle {
                event: protocol::LifecycleEvent::Finish,
                ..
            }) => finished = true,
            Ok(Report::Activity { .. }) => activity = true,
            Ok(_) => {}
            Err(_) => return (finished, activity),
        }
    }
}

/// After a restart, a record whose Adapter could not start the Harness still converges
/// through Finish, but recovery must not invent Activity for a prompt no Harness received.
#[tokio::test(flavor = "multi_thread")]
async fn restart_recovery_does_not_upload_activity_for_a_failed_submission() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::claude_yaml(&hub.url, 1, "/bin/true"));
    let task_dir = home.worker_tasks_dir().join("JQTHCSNE7YRFEMTX");
    ensure_private_dir(&home.worker_tasks_dir()).expect("tasks dir");
    ensure_private_dir(&task_dir).expect("task dir");
    std::fs::write(task_dir.join("events.jsonl"), "").expect("events file");

    let mut record = LocalTaskRecord::new(
        TaskId::new("JQTHCSNE7YRFEMTX").unwrap(),
        SlotId::new("slot-1"),
        protocol::ExecutorKind::Claude,
        task_dir,
    );
    // Exactly the state `record_start_failure` persists: registration stands, the start
    // failure is only a local observation, and no execution identity exists.
    record.submit_error = Some("spawn failed".to_owned());
    record.mark_finish_pending();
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

    hub.complete_handshake().await;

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

    support::stop_worker(worker, shutdown).await;
}

/// A record that crashed between registration and the durable `executionRef` cannot prove
/// the Harness started, so recovery keeps the Slot occupied and uploads no Activity.
#[tokio::test(flavor = "multi_thread")]
async fn restart_recovery_does_not_upload_activity_for_an_unproven_execution() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::claude_yaml(&hub.url, 1, "/bin/true"));
    let task_dir = home.worker_tasks_dir().join("366TKB6QJPTHZN8C");
    ensure_private_dir(&home.worker_tasks_dir()).expect("tasks dir");
    ensure_private_dir(&task_dir).expect("task dir");
    std::fs::write(task_dir.join("events.jsonl"), "").expect("events file");

    let record = LocalTaskRecord::new(
        TaskId::new("366TKB6QJPTHZN8C").unwrap(),
        SlotId::new("slot-1"),
        protocol::ExecutorKind::Claude,
        task_dir,
    );
    TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .register_if_absent(record)
        .expect("seed record");

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.complete_handshake().await;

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
        support::occupied_slots(&home),
        vec![SlotId::new("slot-1")],
        "the unprovable Slot stays occupied"
    );

    support::stop_worker(worker, shutdown).await;
}
