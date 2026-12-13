//! Bounded Activity uploads: an oversized backlog is drained as ordered, size-bounded
//! prefixes, a failed or ambiguously acknowledged batch is retried without skipping, an
//! individually oversized record becomes a durable placeholder, and Finish is posted after
//! the final batch. The stub Hub enforces the real 2 MiB request-body bound.
#![cfg(unix)]

use crate::support;

use std::time::Duration;

use execution::{ActivityCheckpoint, CancelReport, LocalTaskRecord, TaskStore};
use protocol::TaskId;
use protocol::{ensure_private_dir, MyrletHome};
use protocol::{ActivityItem, ActivityKind, RunRecord};
use serde_json::json;
use support::{temp_home, write_config, Report};
use tokio::sync::watch;
use worker::runtime::WorkerRuntime;
use worker::WorkerConfig;

/// The locally observed run window a recovered Task's record carries. The Worker must report
/// these values, not the time an upload attempt happens to run.
const OBSERVED_START_MS: i64 = 1_700_000_000_123;
const OBSERVED_END_MS: i64 = 1_700_000_060_456;

/// A fake `claude` event line carrying one assistant message.
fn message_line(text: &str) -> String {
    json!({
        "type": "assistant",
        "message": { "content": [ { "type": "text", "text": text } ] },
        "parent_tool_use_id": null
    })
    .to_string()
}

fn result_line(summary: &str) -> String {
    json!({
        "type": "result",
        "subtype": "success",
        "is_error": false,
        "result": summary,
        "session_id": "session-a"
    })
    .to_string()
}

/// The final `result` of a turn that failed natively (provider retries exhausted).
fn result_line_with_error(summary: &str) -> String {
    json!({
        "type": "result",
        "subtype": "success",
        "is_error": true,
        "terminal_reason": "api_error",
        "api_error_status": 429,
        "result": summary,
        "session_id": "session-a"
    })
    .to_string()
}

/// Seed one Harness Task whose handling has already ended and whose `events.jsonl` holds the
/// given lines. Recovery tails it exactly as after a Worker crash, and the report loop drains
/// the timeline and posts Finish without any real process.
fn seed_finished_claude_task(
    home: &MyrletHome,
    task_id: &str,
    _startup_prompt: &str,
    events: &[String],
) {
    seed_finished_claude_task_with(home, task_id, events, |_| {});
}

/// The same seed with one local-record mutation applied before the Task is registered.
fn seed_finished_claude_task_with(
    home: &MyrletHome,
    task_id: &str,
    events: &[String],
    mutate: impl FnOnce(&mut LocalTaskRecord),
) {
    ensure_private_dir(&home.worker_tasks_dir()).expect("tasks dir");
    let dir = home.worker_tasks_dir().join(task_id);
    ensure_private_dir(&dir).expect("task dir");
    let mut body = events.join("\n");
    body.push('\n');
    std::fs::write(dir.join("events.jsonl"), body).expect("events");
    let mut record = LocalTaskRecord::new(
        TaskId::new(task_id),
        protocol::SlotId::new("slot-1"),
        protocol::ExecutorKind::Claude,
        dir,
    );
    record.started_at_ms = Some(OBSERVED_START_MS);
    record.mark_finish_pending_at(OBSERVED_END_MS);
    record.group_observed_gone = true;
    record.activity = ActivityCheckpoint::fresh();
    mutate(&mut record);
    TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .register_if_absent(record)
        .expect("seed record");
}

/// Start the Worker against `hub` and answer its welcome handshakes.
async fn start_worker(
    hub: &mut support::StubHub,
    home: &MyrletHome,
) -> (
    tokio::task::JoinHandle<Result<(), worker::RuntimeError>>,
    watch::Sender<bool>,
) {
    write_config(home, &support::claude_yaml(&hub.url, 1, "/bin/true"));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home.clone(), config, support::credentials()).expect("run");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });
    hub.complete_handshake().await;
    (worker, shutdown)
}

/// Collect reports until Finish, answering any reconnect handshake in between. Returns every
/// report observed, in order, excluding the final Finish.
async fn collect_until_finish(hub: &mut support::StubHub) -> Vec<Report> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut reports = Vec::new();
    loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "Finish never arrived"
        );
        if let Ok(frame) = tokio::time::timeout(Duration::from_millis(150), hub.next_frame()).await
        {
            if frame["kind"] == "worker.hello" {
                hub.send_frame(support::welcome_frame());
            }
            continue;
        }
        if let Ok(report) =
            tokio::time::timeout(Duration::from_millis(150), hub.next_report()).await
        {
            if matches!(report, Report::Finish { .. }) {
                return reports;
            }
            reports.push(report);
        }
    }
}

fn activity_items(report: &Report) -> Option<&Vec<ActivityItem>> {
    match report {
        Report::Activity {
            items,
            accepted: true,
            ..
        } => Some(items),
        _ => None,
    }
}

fn seqs(report: &Report) -> Vec<u64> {
    activity_items(report)
        .map(|items| items.iter().map(|item| item.seq).collect())
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn incomplete_replay_preserves_the_checkpoint_until_the_original_log_returns() {
    let mut hub = support::start().await;
    let (directory, home) = temp_home();
    let id = "FVKTRMBA3KTBC102";
    let original = directory.path().join("original.jsonl");
    let tool = json!({"type":"assistant","message":{"content":[
        {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"work"}}
    ]}});
    let prefix = format!("{}\n{tool}\n", message_line("accepted"));
    std::fs::write(&original, &prefix).unwrap();
    let mut tailer =
        execution::ActivityTailer::new(execution::HarnessKind::Claude, ActivityCheckpoint::fresh());
    tailer.poll(&original);
    let saved = tailer.checkpoint();
    assert_eq!(saved.pending.len(), 1);
    seed_finished_claude_task_with(&home, id, &[], |r| r.activity = saved.clone());
    let path = home.worker_tasks_dir().join(id).join("events.jsonl");
    protocol::write_private_file_atomic(&path.with_file_name("result.md"), b"independent").unwrap();
    let (worker, shutdown) = start_worker(&mut hub, &home).await;
    let result = hub.next_report().await;
    assert!(
        matches!(result, Report::Result { text: Some(ref text), .. } if text == "independent"),
        "the first reconciliation should send only Result, got {result:?}"
    );
    // Keep the truncated prefix through multiple report ticks. Independent Result
    // reconciliation is allowed, but neither Activity nor a partial archive may commit.
    let deadline = tokio::time::Instant::now() + Duration::from_millis(1250);
    while let Ok(report) = tokio::time::timeout_at(deadline, hub.next_report()).await {
        assert!(
            !matches!(
                report,
                Report::Activity { .. } | Report::Finish { .. } | Report::Archive { .. }
            ),
            "premature report: {report:?}"
        );
    }
    assert_eq!(hub.archive_attempts(), 0);
    let blocked = support::stored_record(&home, id).unwrap();
    assert_eq!(blocked.activity, saved);
    assert!(!blocked.finish_acked() && !blocked.archive_confirmed);
    let completion = json!({"type":"user","message":{"content":[
        {"type":"tool_result","tool_use_id":"t1","content":"done","is_error":false}
    ]}});
    let body = format!("{prefix}{completion}\n{}\n", message_line("new"));
    std::fs::write(&original, &body).unwrap();
    std::fs::rename(original, &path).unwrap();
    let reports = collect_until_finish(&mut hub).await;
    let items: Vec<_> = reports
        .iter()
        .filter_map(activity_items)
        .flatten()
        .collect();
    assert_eq!(
        items.iter().map(|item| item.seq).collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(items[0].kind, ActivityKind::Command);
    let recovered = support::stored_record(&home, id).unwrap();
    assert_eq!(recovered.activity.offset, body.len() as u64);
    assert!(recovered.activity.pending.is_empty());
    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rejected_final_item_does_not_suppress_the_run_before_finish() {
    let mut hub =
        support::start_with_activity_failure(1, axum::http::StatusCode::PAYLOAD_TOO_LARGE).await;
    let (_directory, home) = temp_home();
    seed_finished_claude_task(
        &home,
        "FVKTRMBA3KTBC102",
        "prompt",
        &[message_line("rejected")],
    );
    let (worker, shutdown) = start_worker(&mut hub, &home).await;
    let reports = collect_until_finish(&mut hub).await;
    let attempts = reports
        .iter()
        .filter_map(|report| match report {
            Report::Activity {
                items,
                run,
                accepted,
                ..
            } => Some((
                *accepted,
                items.len(),
                run.as_ref().and_then(|run| run.ended_at_ms),
            )),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        attempts,
        [
            (false, 1, Some(OBSERVED_END_MS)),
            (true, 0, Some(OBSERVED_END_MS))
        ]
    );
    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_oversized_backlog_is_uploaded_as_ordered_bounded_batches_then_finish() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let big = "a".repeat(1024 * 1024);
    seed_finished_claude_task(
        &home,
        "FVKTRMBA3KTBC102",
        "startup prompt",
        &[
            message_line(&big),
            message_line(&big),
            message_line(&big),
            message_line(&big),
            message_line(&big),
        ],
    );
    let (worker, shutdown) = start_worker(&mut hub, &home).await;
    let reports = collect_until_finish(&mut hub).await;

    let mut every_seq = Vec::new();
    let mut batches = 0;
    for report in &reports {
        if let Report::Activity {
            body_bytes,
            accepted,
            items,
            ..
        } = report
        {
            assert!(
                *body_bytes <= support::MAX_BODY_BYTES,
                "every Activity request stays within the Hub body bound: {body_bytes}"
            );
            if *accepted {
                batches += 1;
                every_seq.extend(items.iter().map(|item| item.seq));
            }
        }
    }
    assert!(batches >= 2, "the backlog is split into multiple uploads");
    assert_eq!(
        every_seq,
        vec![0, 1, 2, 3, 4],
        "all messages arrive exactly once, in order"
    );
    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_permanently_rejected_middle_batch_is_dropped_and_finish_still_converges() {
    // Three 1 MiB messages force several batches. A 413 is a permanent, non-retryable
    // rejection of the second batch: replaying it forever would block Finish, so the Worker
    // must drop it (at warn level) and continue with the remaining records.
    let mut hub =
        support::start_with_activity_failure(2, axum::http::StatusCode::PAYLOAD_TOO_LARGE).await;
    let (_directory, home) = temp_home();
    let big = "b".repeat(1024 * 1024);
    seed_finished_claude_task(
        &home,
        "8XMEMW957D1313MV",
        "prompt",
        &[message_line(&big), message_line(&big), message_line(&big)],
    );
    let (worker, shutdown) = start_worker(&mut hub, &home).await;
    // Returning here already proves the acceptance criterion: Finish converges even though a
    // batch was permanently rejected (otherwise this waits until its deadline and panics).
    let reports = collect_until_finish(&mut hub).await;
    support::stop_worker(worker, shutdown).await;

    let attempts: Vec<(Vec<u64>, bool)> = reports
        .iter()
        .filter_map(|report| match report {
            Report::Activity {
                items, accepted, ..
            } => Some((items.iter().map(|item| item.seq).collect(), *accepted)),
            _ => None,
        })
        .collect();
    let rejected = attempts
        .iter()
        .find(|(_, accepted)| !accepted)
        .map(|(seqs, _)| seqs.clone())
        .expect("the rejected 413 attempt is observed");
    assert!(!rejected.is_empty());
    assert_eq!(
        attempts
            .iter()
            .filter(|(seqs, _)| *seqs == rejected)
            .count(),
        1,
        "a permanently rejected batch is dropped instead of being retried forever: {attempts:?}"
    );
    let later: Vec<u64> = attempts
        .iter()
        .filter(|(_, accepted)| *accepted)
        .flat_map(|(seqs, _)| seqs.iter().copied())
        .collect();
    assert!(
        later
            .iter()
            .any(|seq| *seq > rejected.iter().max().copied().unwrap_or_default()),
        "records after the dropped batch still arrive: {attempts:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_batch_acknowledgement_replays_the_same_batch_idempotently() {
    // The first Activity request is stored, then its reply is lost (500).
    let mut hub =
        support::start_with_activity_failure(1, axum::http::StatusCode::INTERNAL_SERVER_ERROR)
            .await;
    let (_directory, home) = temp_home();
    let big = "c".repeat(1024 * 1024);
    seed_finished_claude_task(
        &home,
        "VJ00NS92RD6W9TSS",
        "prompt",
        &[message_line(&big), message_line(&big), message_line(&big)],
    );
    let (worker, shutdown) = start_worker(&mut hub, &home).await;
    let reports = collect_until_finish(&mut hub).await;

    let batches: Vec<&Report> = reports
        .iter()
        .filter(|report| activity_items(report).is_some())
        .collect();
    assert!(batches.len() >= 2);
    assert_eq!(
        seqs(batches[0]),
        seqs(batches[1]),
        "the batch is replayed after its acknowledgement was lost"
    );
    assert!(
        matches!(batches[0], Report::Activity { accepted: true, .. }),
        "the first attempt was accepted before its reply was lost"
    );
    let connection_of = |report: &Report| match report {
        Report::Activity { connection_id, .. } => connection_id.clone(),
        _ => None,
    };
    assert_eq!(
        connection_of(batches[0]),
        connection_of(batches[1]),
        "a retryable failure keeps the live session token instead of reconnecting"
    );
    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_individually_oversized_record_becomes_a_placeholder_and_later_items_still_arrive() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let huge = "d".repeat(3 * 1024 * 1024);
    seed_finished_claude_task(
        &home,
        "VZ9K6TKDFCAWYKJ8",
        "prompt",
        &[message_line(&huge), message_line("later item")],
    );
    let (worker, shutdown) = start_worker(&mut hub, &home).await;
    let reports = collect_until_finish(&mut hub).await;

    let items: Vec<ActivityItem> = reports
        .iter()
        .filter_map(activity_items)
        .flatten()
        .cloned()
        .collect();
    for report in &reports {
        if let Report::Activity { body_bytes, .. } = report {
            assert!(*body_bytes <= support::MAX_BODY_BYTES, "{body_bytes}");
        }
    }
    let placeholder = items
        .iter()
        .find(|item| item.seq == 0)
        .expect("the oversized record's seq is still represented");
    assert_eq!(placeholder.kind, ActivityKind::Message);
    assert!(
        placeholder.is_omitted(),
        "the oversized record is replaced by the documented placeholder"
    );
    assert!(matches!(
        &placeholder.data,
        protocol::ActivityData::Omitted(data) if data.omitted_bytes > 0
    ));
    assert!(
        items.iter().any(|item| item.seq == 1
            && matches!(
                &item.data,
                protocol::ActivityData::Message(data) if data.text == "later item"
            )),
        "records after the oversized one are still delivered"
    );
    let run = reports.iter().find_map(|report| match report {
        Report::Activity { run, .. } => run.clone(),
        _ => None,
    });
    assert!(
        run.is_some_and(|run: RunRecord| run.ended_at_ms.is_some()),
        "the final run record converges"
    );
    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_final_summary_and_run_record_are_uploaded_before_finish() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    seed_finished_claude_task(
        &home,
        "E5ECBYVY3873H38W",
        "prompt",
        &[message_line("working"), result_line("final summary")],
    );
    let (worker, shutdown) = start_worker(&mut hub, &home).await;
    let reports = collect_until_finish(&mut hub).await;

    let final_upload = reports
        .iter()
        .rev()
        .find_map(|report| match report {
            Report::Activity { summary, run, .. } => Some((summary.clone(), run.clone())),
            _ => None,
        })
        .expect("an Activity upload");
    assert_eq!(
        final_upload.0.as_deref(),
        Some("final summary"),
        "the Summary reaches the Hub"
    );
    assert!(
        final_upload
            .1
            .is_some_and(|run: RunRecord| run.ended_at_ms.is_some()
                && run.end_outcome == Some(protocol::RunEndOutcome::Completed)),
        "the finalized run record reaches the Hub with the observed native ending"
    );
    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_final_native_failure_is_reported_before_finish() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    // The process exited cleanly after a final turn that failed natively (provider retries
    // exhausted). The exit status is irrelevant; the terminal result is the evidence.
    seed_finished_claude_task(
        &home,
        "HXT82HWHA8HJNJNG",
        "prompt",
        &[result_line_with_error("rate limited")],
    );
    let (worker, shutdown) = start_worker(&mut hub, &home).await;
    let reports = collect_until_finish(&mut hub).await;
    support::stop_worker(worker, shutdown).await;

    let run = reports
        .iter()
        .rev()
        .find_map(|report| match report {
            Report::Activity { run: Some(run), .. } => Some(run.clone()),
            _ => None,
        })
        .expect("a finalized run record");
    assert_eq!(run.end_outcome, Some(protocol::RunEndOutcome::Failed));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_incomplete_final_turn_reports_no_outcome() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    // A turn opened but never wrote its result before handling ended.
    seed_finished_claude_task(
        &home,
        "G8W0H6W4J4HQPTS7",
        "prompt",
        &[
            json!({"type":"system","subtype":"init","model":"m","session_id":"s"}).to_string(),
            message_line("working"),
        ],
    );
    let (worker, shutdown) = start_worker(&mut hub, &home).await;
    let reports = collect_until_finish(&mut hub).await;
    support::stop_worker(worker, shutdown).await;

    let run = reports
        .iter()
        .rev()
        .find_map(|report| match report {
            Report::Activity { run: Some(run), .. } => Some(run.clone()),
            _ => None,
        })
        .expect("a finalized run record");
    assert_eq!(run.end_outcome, None, "an open final turn is unknown");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_confirmed_cancellation_suppresses_a_completed_outcome() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    seed_finished_claude_task_with(
        &home,
        "XK5JMRZTKWYP6Y63",
        &[result_line("finished before the cancel")],
        |record| {
            record.cancel = Some(CancelReport {
                state: protocol::CancelState::Confirmed,
                reason: Some("operator".into()),
                acked: false,
            });
        },
    );
    let (worker, shutdown) = start_worker(&mut hub, &home).await;
    let reports = collect_until_finish(&mut hub).await;
    support::stop_worker(worker, shutdown).await;

    let run = reports
        .iter()
        .rev()
        .find_map(|report| match report {
            Report::Activity { run: Some(run), .. } => Some(run.clone()),
            _ => None,
        })
        .expect("a finalized run record");
    assert_eq!(
        run.end_outcome, None,
        "an ordinary ending is not reported for a confirmed Myrlet cancellation"
    );
}

/// After a restart the run record must carry the timestamps the Worker observed locally
/// (spawn and end of handling), not the time a later upload attempt happens to run, and it
/// must never fall back to `startedAtMs: None`.
#[tokio::test(flavor = "multi_thread")]
async fn a_recovered_task_reports_its_observed_run_window_not_the_upload_time() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    seed_finished_claude_task(
        &home,
        "EMANS07A7CJ343V7",
        "prompt",
        &[message_line("finished")],
    );
    let (worker, shutdown) = start_worker(&mut hub, &home).await;
    let reports = collect_until_finish(&mut hub).await;
    support::stop_worker(worker, shutdown).await;

    let run = reports
        .iter()
        .find_map(|report| match report {
            Report::Activity { run: Some(run), .. } => Some(run.clone()),
            _ => None,
        })
        .expect("the recovered Task uploads a run record");
    assert_eq!(
        run.started_at_ms,
        Some(OBSERVED_START_MS),
        "the persisted spawn time is reported, never startedAtMs: None"
    );
    assert_eq!(
        run.ended_at_ms,
        Some(OBSERVED_END_MS),
        "the observed end time is reported, not the upload attempt time"
    );
}

/// A final Summary larger than the Hub's request bound must not produce a permanently rejected
/// POST. The Worker replaces it with an explicit note, keeps every request within the bound,
/// and still converges Finish (review finding on #75).
#[tokio::test(flavor = "multi_thread")]
async fn an_oversized_summary_is_bounded_and_finish_still_converges() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let huge = "s".repeat(3 * 1024 * 1024);
    seed_finished_claude_task(
        &home,
        "ZJ4NM3DJZM5FK991",
        "startup prompt",
        &[message_line("kept message"), result_line(&huge)],
    );

    let (worker, shutdown) = start_worker(&mut hub, &home).await;
    let reports = collect_until_finish(&mut hub).await;
    support::stop_worker(worker, shutdown).await;

    let mut saw_summary_note = false;
    for report in &reports {
        if let Report::Activity {
            body_bytes,
            summary,
            ..
        } = report
        {
            assert!(
                *body_bytes <= support::MAX_BODY_BYTES,
                "every Activity request stays within the Hub bound: {body_bytes}"
            );
            if summary
                .as_deref()
                .is_some_and(|summary| summary.contains("summary omitted by Worker"))
            {
                saw_summary_note = true;
            }
        }
    }
    assert!(
        saw_summary_note,
        "the oversized Summary is replaced by an explicit, diagnosable note"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_event_larger_than_the_read_chunk_is_omitted_then_finish_converges() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let huge = "x".repeat(5 * 1024 * 1024);
    seed_finished_claude_task(
        &home,
        "WYSPVQ8R0VY82YEN",
        "prompt",
        &[
            r#"{"type":"system","subtype":"init","model":"model-a","session_id":"session-a"}"#
                .to_owned(),
            message_line(&huge),
            message_line("later"),
            result_line("final summary"),
        ],
    );
    let (worker, shutdown) = start_worker(&mut hub, &home).await;
    let reports = collect_until_finish(&mut hub).await;
    let items: Vec<_> = reports
        .iter()
        .filter_map(activity_items)
        .flatten()
        .collect();
    assert_eq!(
        items.iter().map(|item| item.seq).collect::<Vec<_>>(),
        vec![0, 1, 2, 3, 4],
        "the Session and Turn starts, the omitted record, the next message, and the \
         closing Turn End"
    );
    assert!(matches!(
        &items[2].data,
        protocol::ActivityData::Message(data)
            if data.text.contains("exceeds the 4 MiB event read limit")
    ));
    assert!(matches!(
        &items[3].data,
        protocol::ActivityData::Message(data) if data.text == "later"
    ));
    assert!(matches!(
        &items[4].data,
        protocol::ActivityData::Lifecycle(data)
            if data.scope == protocol::LifecycleScope::Turn
                && data.phase == protocol::LifecyclePhase::End
    ));
    assert!(reports.iter().any(|report| matches!(
        report,
        Report::Activity { summary: Some(summary), .. } if summary == "final summary"
    )));
    support::stop_worker(worker, shutdown).await;
}
