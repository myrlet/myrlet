//! Bounded Activity uploads: an oversized backlog is drained as ordered, size-bounded
//! prefixes, a failed or ambiguously acknowledged batch is retried without skipping, an
//! individually oversized record becomes a durable placeholder, and Finish is posted after
//! the final batch. The stub Hub enforces the real 2 MiB request-body bound.
#![cfg(unix)]

use crate::support;

use std::time::Duration;

use execution::{CancelReport, LocalTaskRecord, TaskStore};
use protocol::TaskId;
use protocol::{ensure_private_dir, MyrletHome};
use protocol::{ActivityItem, RunRecord};
use serde_json::json;
use support::{temp_home, write_config, Report};
use tokio::sync::watch;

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
    protocol::write_private_file_atomic(&dir.join("events.jsonl"), body.as_bytes())
        .expect("events");
    let mut record = LocalTaskRecord::new(
        TaskId::new(task_id).unwrap(),
        protocol::SlotId::new("slot-1"),
        protocol::ExecutorKind::Claude,
        dir,
    );
    record.started_at_ms = Some(OBSERVED_START_MS);
    record.mark_finish_pending_at(OBSERVED_END_MS);
    record.group_observed_gone = true;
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
    let (worker, shutdown) = support::spawn_configured(home);
    hub.complete_handshake().await;
    (worker, shutdown)
}

/// Collect reports until Finish, answering any reconnect handshake in between. Returns every
/// report observed, in order, excluding the final Finish.
async fn collect_until_finish(hub: &mut support::StubHub) -> Vec<Report> {
    collect_until_finish_when(hub, |_| true).await
}

/// Collect reports until Finish and then until `settled` observes the reports the test needs.
///
/// Activity uploads and Progress retries are independent of Finish, so a fixed quiet window
/// after Finish can return before a slow batch arrives under parallel test load. A caller
/// whose assertions need those reports says when they are complete; a quiet drain still
/// follows so trailing duplicate or retry reports are observed before returning.
async fn collect_until_finish_when(
    hub: &mut support::StubHub,
    mut settled: impl FnMut(&[Report]) -> bool,
) -> Vec<Report> {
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
            if matches!(
                report,
                Report::Lifecycle {
                    event: protocol::LifecycleEvent::Finish,
                    ..
                }
            ) {
                let settle_deadline = tokio::time::Instant::now() + Duration::from_secs(15);
                loop {
                    if settled(&reports) {
                        let mut quiet = tokio::time::Instant::now() + Duration::from_millis(400);
                        while tokio::time::Instant::now() < quiet {
                            if let Ok(later) =
                                tokio::time::timeout(Duration::from_millis(100), hub.next_report())
                                    .await
                            {
                                reports.push(later);
                                quiet = tokio::time::Instant::now() + Duration::from_millis(200);
                            }
                        }
                        return reports;
                    }
                    if tokio::time::Instant::now() >= settle_deadline {
                        return reports;
                    }
                    if let Ok(later) =
                        tokio::time::timeout(Duration::from_millis(100), hub.next_report()).await
                    {
                        reports.push(later);
                    }
                }
            }
            reports.push(report);
        }
    }
}

fn accepted_batches(reports: &[Report]) -> usize {
    reports
        .iter()
        .filter(|report| activity_items(report).is_some())
        .count()
}

fn accepted_seqs(reports: &[Report]) -> Vec<u64> {
    reports
        .iter()
        .filter_map(activity_items)
        .flatten()
        .map(|item| item.seq)
        .collect()
}

fn activity_runs(reports: &[Report]) -> impl Iterator<Item = &RunRecord> {
    reports.iter().filter_map(|report| match report {
        Report::Activity { run: Some(run), .. } => Some(run),
        _ => None,
    })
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
async fn a_restored_unresolved_tool_finalizes_incomplete_with_its_prior_payload() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let id = "A7Q9M3V2X8K4P6RN";
    let start = json!({
        "type": "assistant",
        "message": { "content": [ {
            "type": "tool_use",
            "id": "t1",
            "name": "Bash",
            "input": { "command": "sleep 5" }
        } ] },
        "parent_tool_use_id": null
    })
    .to_string();
    let accepted = format!("{start}\n");
    seed_finished_claude_task(&home, id, "prompt", &[start]);
    let checkpoint = execution::ActivityCheckpoint {
        offset: accepted.len() as u64,
        next_seq: 1,
        pending: vec![execution::PendingCorrelation {
            key: "tool:t1".to_owned(),
            item: ActivityItem {
                seq: 0,
                data: protocol::ActivityData::ToolCall(protocol::ToolCallData {
                    status: protocol::ActivityStatus::Running,
                    duration_ms: None,
                    is_error: None,
                    progress: Some("elapsed 3s".to_owned()),
                    name: "Bash".to_owned(),
                    category: None,
                    input: Some(json!({"command": "sleep 5"})),
                    output: None,
                    truncated: None,
                    original_bytes: None,
                }),
                round_number: Some(1),
                source_type: Some("tool_use".to_owned()),
                source_subtype: Some("Bash".to_owned()),
                source_id: Some("t1".to_owned()),
                parent_seq: None,
                timestamp_ms: None,
                received_at_ms: None,
            },
        }],
        omitted_pending_correlations: 0,
        terminal: Vec::new(),
        omitted_terminal_correlations: 0,
        facts: execution::RunFacts::default(),
        parser_state: None,
        rounds: Vec::new(),
        tool_metrics: Vec::new(),
        incomplete_tool_rounds: Vec::new(),
        tool_metrics_tracked: true,
    };
    execution::save_activity_checkpoint(
        &home.worker_tasks_dir().join(id).join("activity.json"),
        &checkpoint,
    )
    .expect("activity checkpoint");
    let (worker, shutdown) = start_worker(&mut hub, &home).await;
    let reports =
        collect_until_finish_when(&mut hub, |reports| accepted_seqs(reports).contains(&0)).await;
    support::stop_worker(worker, shutdown).await;

    let items: Vec<ActivityItem> = reports
        .iter()
        .filter_map(activity_items)
        .flatten()
        .cloned()
        .collect();
    let item = items
        .iter()
        .find(|item| item.seq == 0)
        .expect("the restored open item is uploaded after restart");
    assert_eq!(item.round_number, Some(1));
    assert!(matches!(
        &item.data,
        protocol::ActivityData::ToolCall(data)
            if data.status == protocol::ActivityStatus::Incomplete
                && data.name == "Bash"
                && data.input == Some(json!({"command": "sleep 5"}))
                && data.progress.as_deref() == Some("elapsed 3s")
    ));
    assert!(
        !items.iter().any(|item| matches!(
            &item.data,
            protocol::ActivityData::ToolCall(data)
                if data.status == protocol::ActivityStatus::Completed
        )),
        "missing completion evidence is never invented as success"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_corrupt_checkpoint_is_not_silently_reset_to_zero() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let id = "CRPTCHKPT0000001";
    seed_finished_claude_task(
        &home,
        id,
        "prompt",
        &[message_line(
            "replayed only if the checkpoint were silently reset",
        )],
    );
    let path = home.worker_tasks_dir().join(id).join("activity.json");
    protocol::write_private_file_atomic(&path, b"{corrupt").expect("corrupt checkpoint");
    let (worker, shutdown) = start_worker(&mut hub, &home).await;
    let reports = collect_until_finish(&mut hub).await;
    support::stop_worker(worker, shutdown).await;

    assert!(
        reports
            .iter()
            .all(|report| !matches!(report, Report::Activity { .. })),
        "a corrupt checkpoint must not silently reset offset and replay from seq 0"
    );
    assert_eq!(
        std::fs::read(&path).unwrap(),
        b"{corrupt",
        "the rejected checkpoint is preserved rather than overwritten"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_observation_source_does_not_hold_finish_or_replace_the_archive() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let id = "FVKTRMBA3KTBC102";
    seed_finished_claude_task_with(&home, id, &[], |_| {});
    let checkpoint = execution::ActivityCheckpoint {
        offset: 2000,
        ..execution::ActivityCheckpoint::fresh()
    };
    execution::save_activity_checkpoint(
        &home.worker_tasks_dir().join(id).join("activity.json"),
        &checkpoint,
    )
    .expect("activity checkpoint");
    let (worker, shutdown) = start_worker(&mut hub, &home).await;
    collect_until_finish(&mut hub).await;
    assert_eq!(hub.archive_attempts(), 0);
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
    let reports = collect_until_finish_when(&mut hub, |reports| {
        reports
            .iter()
            .filter(|report| matches!(report, Report::Activity { .. }))
            .count()
            >= 2
    })
    .await;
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
    let reports = collect_until_finish_when(&mut hub, |reports| {
        accepted_batches(reports) >= 2 && accepted_seqs(reports).len() >= 5
    })
    .await;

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
    assert!(!every_seq.is_empty());
    assert!(every_seq.windows(2).all(|p| p[0] < p[1]));
    assert!(
        every_seq.iter().all(|seq| *seq < 5),
        "all displayed observations originate in this stream"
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
    let reports = collect_until_finish_when(&mut hub, |reports| {
        let rejected_max = reports
            .iter()
            .filter_map(|report| match report {
                Report::Activity {
                    items,
                    accepted: false,
                    ..
                } => items.iter().map(|item| item.seq).max(),
                _ => None,
            })
            .max();
        let accepted_max = reports
            .iter()
            .filter_map(|report| match report {
                Report::Activity {
                    items,
                    accepted: true,
                    ..
                } => items.iter().map(|item| item.seq).max(),
                _ => None,
            })
            .max();
        matches!((rejected_max, accepted_max), (Some(rejected), Some(accepted)) if accepted > rejected)
    })
    .await;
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
async fn a_lost_activity_ack_does_not_replay_the_batch() {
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
    let reports = collect_until_finish_when(&mut hub, |reports| {
        accepted_batches(reports) >= 2 && accepted_seqs(reports).len() >= 3
    })
    .await;

    let batches: Vec<&Report> = reports
        .iter()
        .filter(|report| activity_items(report).is_some())
        .collect();
    assert!(batches.len() >= 2);
    assert_ne!(
        seqs(batches[0]),
        seqs(batches[1]),
        "a lost reply must not trigger replay"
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
    let reports = collect_until_finish_when(&mut hub, |reports| {
        let seqs = accepted_seqs(reports);
        seqs.contains(&0)
            && seqs.contains(&1)
            && activity_runs(reports).any(|run| run.ended_at_ms.is_some())
    })
    .await;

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
    assert!(placeholder.is_omitted());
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

/// Start a live fake `claude` whose stdout is the given shell body, then complete the
/// handshake. Used by tests that need a genuinely observed native settle.
async fn start_live_claude(
    hub: &mut support::StubHub,
    home: &MyrletHome,
    body: &str,
) -> (
    tokio::task::JoinHandle<Result<(), worker::RuntimeError>>,
    watch::Sender<bool>,
) {
    use std::os::unix::fs::PermissionsExt;
    let fake = home.worker_dir().join("fake-claude");
    std::fs::write(
        &fake,
        format!("#!/bin/sh\nIFS= read -r prompt || exit 1\n{body}\ncat >/dev/null\n"),
    )
    .expect("write fake claude");
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    write_config(
        home,
        &support::claude_yaml(&hub.url, 1, fake.to_str().expect("utf-8 path")),
    );
    let (worker, shutdown) = support::spawn_configured(home);
    hub.complete_handshake().await;
    (worker, shutdown)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_final_assistant_output_and_run_record_are_uploaded_before_finish() {
    let mut hub = support::start_with_claude_executor().await;
    let (_directory, home) = temp_home();
    let body = format!(
        "printf '%s\\n' '{}' '{}' '{}'",
        message_line("working"),
        message_line("final answer"),
        result_line("native summary"),
    );
    let (worker, shutdown) = start_live_claude(&mut hub, &home, &body).await;
    hub.send_frame(support::wakeup_frame("E5ECBYVY3873H38W"));
    let reports = collect_until_finish_when(&mut hub, |reports| {
        settle_output(reports).is_some()
            && activity_runs(reports)
                .any(|run| run.end_outcome == Some(protocol::RunEndOutcome::Completed))
            && reports.iter().any(|report| {
                matches!(
                    report,
                    support::Report::RoundResult { text: Some(text), .. }
                        if text == "native summary"
                )
            })
    })
    .await;

    // Activity keeps its last complete assistant message, while the Round Result is the
    // Claude result.result field reported independently of Activity.
    let output = settle_output(&reports).expect("the settling Round carries its final output");
    assert!(
        matches!(
            &output.data,
            protocol::ActivityData::Message(data) if data.text == "final answer"
        ),
        "the real final assistant output is canonical Activity: {output:?}"
    );
    assert!(
        reports.iter().any(|report| matches!(
            report,
            support::Report::RoundResult { text: Some(text), .. } if text == "native summary"
        )),
        "the Round Result uses result.result and is reported independently of Activity"
    );
    let final_upload = reports
        .iter()
        .rev()
        .find_map(|report| match report {
            Report::Activity { run, .. } => run.clone(),
            _ => None,
        })
        .expect("an Activity upload");
    assert!(
        final_upload.ended_at_ms.is_some()
            && final_upload.end_outcome == Some(protocol::RunEndOutcome::Completed),
        "the finalized run record reaches the Hub with the observed native ending"
    );
    support::stop_worker(worker, shutdown).await;
}

/// The canonical final output of the settling Round, as published on its ordered report.
fn settle_output(reports: &[Report]) -> Option<ActivityItem> {
    reports.iter().rev().find_map(|report| {
        let Report::Activity {
            items,
            accepted: true,
            ..
        } = report
        else {
            return None;
        };
        items
            .iter()
            .rev()
            .find(|item| {
                matches!(
                    &item.data,
                    protocol::ActivityData::Message(data)
                        if data.role == protocol::MessageRole::Assistant
                            && data.status == protocol::ActivityStatus::Completed
                            && !data.text.trim().is_empty()
                )
            })
            .cloned()
    })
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
    let reports = collect_until_finish_when(&mut hub, |reports| {
        activity_runs(reports).any(|run| run.end_outcome == Some(protocol::RunEndOutcome::Failed))
    })
    .await;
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
    let reports =
        collect_until_finish_when(&mut hub, |reports| activity_runs(reports).next().is_some())
            .await;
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
    let reports =
        collect_until_finish_when(&mut hub, |reports| activity_runs(reports).next().is_some())
            .await;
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
    let reports = collect_until_finish_when(&mut hub, |reports| {
        activity_runs(reports).any(|run| run.ended_at_ms == Some(OBSERVED_END_MS))
    })
    .await;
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

/// A native `result` far larger than the Hub's request bound is bounded on the Round Result
/// path and never becomes a fabricated Summary. The Round's real assistant output stays
/// canonical in Activity, every request stays within the bound, and Finish still converges.
#[tokio::test(flavor = "multi_thread")]
async fn an_oversized_native_result_does_not_replace_the_assistant_output() {
    let mut hub = support::start_with_claude_executor().await;
    let (_directory, home) = temp_home();
    let huge = "s".repeat(3 * 1024 * 1024);
    // The 3 MiB native `result` is bounded by the Round Result path rather than uploaded
    // whole; the assistant message remains canonical in Activity.
    let body = format!(
        "printf '%s\\n' '{}' '{}'",
        message_line("kept message"),
        result_line(&huge),
    );
    let (worker, shutdown) = start_live_claude(&mut hub, &home, &body).await;
    hub.send_frame(support::wakeup_frame("ZJ4NM3DJZM5FK991"));
    let reports =
        collect_until_finish_when(&mut hub, |reports| settle_output(reports).is_some()).await;
    support::stop_worker(worker, shutdown).await;

    for report in &reports {
        if let Report::Activity { body_bytes, .. } = report {
            assert!(
                *body_bytes <= support::MAX_BODY_BYTES,
                "every Activity request stays within the Hub bound: {body_bytes}"
            );
        }
    }

    // The optional final output is the real complete assistant message, not the oversized
    // native summary and not a placeholder for it.
    let output = settle_output(&reports).expect("the settling Round carries its final output");
    assert!(
        matches!(
            &output.data,
            protocol::ActivityData::Message(data) if data.text == "kept message"
        ),
        "the oversized native summary is absent, leaving real assistant output: {output:?}"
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
    let reports = collect_until_finish_when(&mut hub, |reports| {
        let seqs = accepted_seqs(reports);
        [0, 1, 2].iter().all(|seq| seqs.contains(seq))
    })
    .await;
    let items: Vec<_> = reports
        .iter()
        .filter_map(activity_items)
        .flatten()
        .collect();
    assert_eq!(
        items.iter().map(|item| item.seq).collect::<Vec<_>>(),
        vec![0, 1, 2],
        "the Session start, the omitted record, and the next message; plain Turn \
         boundaries are filtered"
    );
    assert!(matches!(
        &items[0].data,
        protocol::ActivityData::Lifecycle(data)
            if data.scope == protocol::LifecycleScope::Session
                && data.phase == protocol::LifecyclePhase::Start
    ));
    assert!(matches!(
        &items[1].data,
        protocol::ActivityData::Message(data)
            if data.text.contains("exceeds the 4 MiB event read limit")
    ));
    assert!(matches!(
        &items[2].data,
        protocol::ActivityData::Message(data) if data.text == "later"
    ));
    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn activity_is_uploaded_when_lifecycle_posts_fail() {
    let mut hub = support::start_with_failing_lifecycle().await;
    let (_directory, home) = temp_home();
    seed_finished_claude_task(
        &home,
        "FVKTRMBA3KTBC102",
        "prompt",
        &[message_line("still observed")],
    );
    let (worker, shutdown) = start_worker(&mut hub, &home).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut saw_lifecycle = false;
    let mut saw_activity = false;
    while tokio::time::Instant::now() < deadline && !(saw_lifecycle && saw_activity) {
        if let Ok(report) =
            tokio::time::timeout(Duration::from_millis(200), hub.next_report()).await
        {
            match report {
                Report::Lifecycle { .. } => saw_lifecycle = true,
                Report::Activity {
                    accepted: true,
                    items,
                    ..
                } if !items.is_empty() => saw_activity = true,
                _ => {}
            }
        }
    }
    assert!(saw_lifecycle, "the lifecycle post was attempted");
    assert!(
        saw_activity,
        "activity is uploaded even when every lifecycle post fails"
    );
    support::stop_worker(worker, shutdown).await;
}

/// Start a fake `claude` that runs `script` after the startup prompt and then exits, so the
/// observed process-group disappearance drives Finish.
async fn start_exiting_claude(
    hub: &mut support::StubHub,
    home: &MyrletHome,
    script: &str,
) -> (
    tokio::task::JoinHandle<Result<(), worker::RuntimeError>>,
    watch::Sender<bool>,
) {
    use std::os::unix::fs::PermissionsExt;
    let fake = home.worker_dir().join("fake-claude");
    std::fs::write(
        &fake,
        format!("#!/bin/sh\nIFS= read -r prompt || exit 1\n{script}\n"),
    )
    .expect("write fake claude");
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    write_config(
        home,
        &support::claude_yaml(&hub.url, 1, fake.to_str().expect("utf-8 path")),
    );
    let (worker, shutdown) = support::spawn_configured(home);
    hub.complete_handshake().await;
    (worker, shutdown)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_progress_post_before_settle_is_retired_and_finish_converges() {
    const TASK: &str = "R3P5T7V9X1Z3B5D7";
    let mut hub = support::start_with_claude_lost_progress_ack(1).await;
    let (_directory, home) = temp_home();
    let script = r#"umask 077
mkdir -p rounds/1
printf '%s' '{"progress":[{"index":1,"title":"Before settle","status":"running","estimateMin":1}]}' > rounds/1/progress.json
printf '%s\n' '{"type":"assistant","message":{"content":[]},"parent_tool_use_id":null}'
printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"session_id":"session-a"}'"#;
    let (worker, shutdown) = start_exiting_claude(&mut hub, &home, script).await;
    hub.send_frame(support::wakeup_frame(TASK));
    let reports = collect_until_finish_when(&mut hub, |reports| {
        reports.iter().any(|report| {
            matches!(
                report,
                Report::Progress { report, .. }
                    if report.progress[0].title == "Before settle"
            )
        }) && reports.iter().any(|report| {
            matches!(
                report,
                Report::Lifecycle {
                    event: protocol::LifecycleEvent::Settle {
                        round_number: 1,
                        ..
                    },
                    ..
                }
            )
        })
    })
    .await;

    assert!(
        reports.iter().any(|report| matches!(
            report,
            Report::Progress { report, .. }
                if report.progress[0].title == "Before settle"
        )),
        "the failed pre-Settle Progress POST is observed: {reports:?}"
    );
    assert!(
        reports.iter().any(|report| matches!(
            report,
            Report::Lifecycle {
                event: protocol::LifecycleEvent::Settle {
                    round_number: 1,
                    ..
                },
                ..
            }
        )),
        "the Round settles after the failed Progress POST: {reports:?}"
    );
    assert!(
        support::eventually(
            || support::stored_record(&home, TASK).is_some_and(|record| record.settled()),
            Duration::from_secs(10)
        )
        .await,
        "the retired Progress intent no longer keeps the Task unsettled"
    );
    let record = support::stored_record(&home, TASK).expect("record");
    assert!(
        record
            .round_progress
            .iter()
            .all(|progress| progress.pending.is_none()),
        "a pending Progress intent is retired when Settle is acknowledged: {record:?}"
    );
    let retried = tokio::time::timeout(Duration::from_millis(1200), async {
        loop {
            if matches!(hub.next_report().await, Report::Progress { .. }) {
                return;
            }
        }
    })
    .await;
    assert!(
        retried.is_err(),
        "a settled Round does not retry its retired Progress"
    );
    support::stop_worker(worker, shutdown).await;
}
