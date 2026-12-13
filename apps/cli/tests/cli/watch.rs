//! Targeted `watch`: wait for named Tasks without polling `show`.
//!
//! Every mode drives the stub Hub's authoritative Task state, so an assertion on the
//! decision object also proves which read observed it.

use std::time::{Duration, Instant};

use crate::support::*;

fn set_status(hub: &Hub, id: &str, status: &str) {
    hub.task_statuses
        .lock()
        .unwrap()
        .insert(id.to_string(), status.to_string());
}

fn finish_later(hub: &Hub, id: &str, status: &str) {
    *hub.targeted_task.lock().unwrap() = Some((id.to_string(), status.to_string()));
}

fn set_mode(hub: &Hub, mode: EventsMode) {
    *hub.events_mode.lock().unwrap() = mode;
}

fn event_requests(hub: &Hub) -> usize {
    hub.all()
        .iter()
        .filter(|request| request.path == "/v1/events")
        .count()
}

fn task_reads(hub: &Hub, id: &str) -> usize {
    let path = format!("/v1/tasks/{id}");
    hub.all()
        .iter()
        .filter(|request| request.path == path)
        .count()
}

fn delay_task_read(hub: &Hub, id: &str, delay: Duration) {
    hub.task_read_delays
        .lock()
        .unwrap()
        .insert(id.to_string(), delay);
}

/// Targeted stdout carries exactly one compact decision object; nothing else leaks.
fn decision(out: &str) -> Value {
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines.len(),
        1,
        "targeted stdout must carry exactly one decision line: {out:?}"
    );
    serde_json::from_str(lines[0]).expect("the decision line is one JSON object")
}

#[tokio::test]
async fn an_already_terminal_target_returns_without_opening_the_stream() {
    let hub = Hub::default();
    set_status(&hub, "VDEF9MW1430B91M0", "finished");
    set_status(&hub, "B1HVFTVC1MGC2PSK", "dispatched");
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &["--json", "watch", "VDEF9MW1430B91M0", "B1HVFTVC1MGC2PSK"],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = decision(&out);
    assert_eq!(decision["outcome"], "terminal");
    assert_eq!(
        decision["terminal"],
        json!([{ "kind":"execution", "id": "VDEF9MW1430B91M0", "status": "finished" }])
    );
    assert_eq!(decision["remaining"], json!(["B1HVFTVC1MGC2PSK"]));

    // The cursor is anchored before any target is read, and no stream is opened.
    let paths: Vec<String> = hub
        .all()
        .iter()
        .map(|request| request.path.clone())
        .collect();
    assert!(
        paths[0].starts_with("/v1/tasks?"),
        "the anchor must come first: {paths:?}"
    );
    assert_eq!(paths[1], "/v1/tasks/VDEF9MW1430B91M0", "{paths:?}");
    assert_eq!(paths[2], "/v1/tasks/B1HVFTVC1MGC2PSK", "{paths:?}");
    assert_eq!(event_requests(&hub), 0, "{paths:?}");
}

#[tokio::test]
async fn a_target_finishing_between_the_initial_read_and_subscription_wakes_the_watch() {
    let hub = Hub::default();
    set_status(&hub, "VDEF9MW1430B91M0", "dispatched");
    finish_later(&hub, "VDEF9MW1430B91M0", "finished");
    set_mode(&hub, EventsMode::TerminalOnFirstEvent);
    let url = start(hub.clone()).await;

    let (out, err) = ok(&["--json", "watch", "VDEF9MW1430B91M0"], &url).await;
    assert_eq!(err, "");
    let decision = decision(&out);
    assert_eq!(decision["outcome"], "terminal");
    assert_eq!(
        decision["terminal"],
        json!([{ "kind":"execution", "id": "VDEF9MW1430B91M0", "status": "finished" }])
    );
    assert_eq!(decision["remaining"], json!([]));
    assert_eq!(event_requests(&hub), 1);
    // One read before subscribing and one after the replayed event: the initial read saw
    // a non-terminal Task, so the decision came from a fresh authoritative read.
    assert!(task_reads(&hub, "VDEF9MW1430B91M0") >= 2);
}

#[tokio::test]
async fn unrelated_events_do_not_wake_and_any_terminal_target_is_reported() {
    let hub = Hub::default();
    set_status(&hub, "VDEF9MW1430B91M0", "dispatched");
    set_status(&hub, "B1HVFTVC1MGC2PSK", "queued");
    finish_later(&hub, "B1HVFTVC1MGC2PSK", "cancelled");
    set_mode(&hub, EventsMode::UnrelatedThenTerminal);
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &["--json", "watch", "VDEF9MW1430B91M0", "B1HVFTVC1MGC2PSK"],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = decision(&out);
    assert_eq!(decision["outcome"], "terminal");
    assert_eq!(
        decision["terminal"],
        json!([{ "kind":"execution", "id": "B1HVFTVC1MGC2PSK", "status": "cancelled" }])
    );
    assert_eq!(decision["remaining"], json!(["VDEF9MW1430B91M0"]));
    // The first stream carried only an unrelated Task's event; the watch kept waiting.
    assert!(
        event_requests(&hub) >= 2,
        "unrelated events must not end the wait"
    );
}

#[tokio::test]
async fn an_explicit_timeout_exits_8_and_reports_outstanding_targets() {
    let hub = Hub::default();
    set_status(&hub, "VDEF9MW1430B91M0", "dispatched");
    set_status(&hub, "B1HVFTVC1MGC2PSK", "queued");
    set_mode(&hub, EventsMode::Quiet);
    let url = start(hub.clone()).await;

    let started = Instant::now();
    let (code, out, err) = run(
        &[
            "--json",
            "watch",
            "VDEF9MW1430B91M0",
            "B1HVFTVC1MGC2PSK",
            "--timeout",
            "1",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["terminal"], json!([]));
    assert_eq!(
        decision["remaining"],
        json!(["VDEF9MW1430B91M0", "B1HVFTVC1MGC2PSK"])
    );
    assert!(
        started.elapsed() >= Duration::from_secs(1),
        "the whole-command deadline must cover the quiet stream"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the deadline is bounded"
    );
}

#[tokio::test]
async fn a_clean_end_without_events_reconnects_until_the_deadline() {
    let hub = Hub::default();
    set_status(&hub, "VDEF9MW1430B91M0", "dispatched");
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &["--json", "watch", "VDEF9MW1430B91M0", "--timeout", "1"],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["remaining"], json!(["VDEF9MW1430B91M0"]));
    assert!(
        event_requests(&hub) >= 2,
        "a clean EOF is a reconnect, not an exit"
    );
}

#[tokio::test]
async fn a_later_read_timeout_keeps_an_already_confirmed_terminal_target() {
    let hub = Hub::default();
    set_status(&hub, "VDEF9MW1430B91M0", "finished");
    set_status(&hub, "B1HVFTVC1MGC2PSK", "dispatched");
    // The second target read outlives the whole-command deadline.
    delay_task_read(&hub, "B1HVFTVC1MGC2PSK", Duration::from_secs(5));
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "VDEF9MW1430B91M0",
            "B1HVFTVC1MGC2PSK",
            "--timeout",
            "1",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    // The `any` condition was already satisfied, so the deadline must not override it.
    let decision = decision(&out);
    assert_eq!(decision["outcome"], "terminal");
    assert_eq!(
        decision["terminal"],
        json!([{ "kind":"execution", "id": "VDEF9MW1430B91M0", "status": "finished" }])
    );
    // The unread target stays outstanding and the unfabricated order is preserved.
    assert_eq!(decision["remaining"], json!(["B1HVFTVC1MGC2PSK"]));
}

#[tokio::test]
async fn a_deadline_during_a_later_read_without_a_terminal_target_still_times_out() {
    let hub = Hub::default();
    set_status(&hub, "VDEF9MW1430B91M0", "dispatched");
    delay_task_read(&hub, "B1HVFTVC1MGC2PSK", Duration::from_secs(5));
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &[
            "--json",
            "watch",
            "VDEF9MW1430B91M0",
            "B1HVFTVC1MGC2PSK",
            "--timeout",
            "1",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["terminal"], json!([]));
    assert_eq!(
        decision["remaining"],
        json!(["VDEF9MW1430B91M0", "B1HVFTVC1MGC2PSK"])
    );
}

#[tokio::test]
async fn a_missing_target_is_fatal_and_never_waits() {
    let hub = Hub::default();
    hub.missing_tasks
        .lock()
        .unwrap()
        .insert("SA1RAF6KZMGAC1XC".to_string());
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &["--json", "watch", "SA1RAF6KZMGAC1XC"],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(out.is_empty(), "{out}");
    let error: Value = serde_json::from_str(err.trim()).expect("stderr is one JSON object");
    assert_eq!(error["error"]["exitCode"], 1);
    assert!(
        error["error"]["message"].as_str().unwrap().contains("404"),
        "{err}"
    );
    assert_eq!(event_requests(&hub), 0);
}

#[tokio::test]
async fn a_forbidden_target_is_fatal_and_never_waits() {
    let hub = Hub::default();
    hub.forbidden_tasks
        .lock()
        .unwrap()
        .insert("XAMSBNKJDRW852FN".to_string());
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &["--json", "watch", "XAMSBNKJDRW852FN"],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(out.is_empty(), "{out}");
    let error: Value = serde_json::from_str(err.trim()).expect("stderr is one JSON object");
    assert_eq!(error["error"]["exitCode"], 1);
    assert!(
        error["error"]["message"].as_str().unwrap().contains("403"),
        "{err}"
    );
    assert_eq!(event_requests(&hub), 0);
}

#[tokio::test]
async fn an_expired_cursor_reanchors_then_rereads_authoritative_state() {
    let hub = Hub::default();
    set_status(&hub, "VDEF9MW1430B91M0", "dispatched");
    finish_later(&hub, "VDEF9MW1430B91M0", "finished");
    set_mode(&hub, EventsMode::ExpireAfterTerminal);
    let url = start(hub.clone()).await;

    let (out, err) = ok(&["--json", "watch", "VDEF9MW1430B91M0"], &url).await;
    assert_eq!(err, "");
    let decision = decision(&out);
    assert_eq!(decision["outcome"], "terminal");
    assert_eq!(
        decision["terminal"],
        json!([{ "kind":"execution", "id": "VDEF9MW1430B91M0", "status": "finished" }])
    );
    assert_eq!(decision["remaining"], json!([]));

    // The fresh anchor and the terminal read both happen after the expired stream.
    let paths: Vec<String> = hub
        .all()
        .iter()
        .map(|request| request.path.clone())
        .collect();
    let events = paths
        .iter()
        .position(|path| path == "/v1/events")
        .expect("the stream was opened");
    assert!(
        paths[events + 1].starts_with("/v1/tasks?"),
        "a new anchor must precede the re-read: {paths:?}"
    );
    assert_eq!(paths[events + 2], "/v1/tasks/VDEF9MW1430B91M0", "{paths:?}");
}

#[tokio::test]
async fn a_transient_stream_failure_reconnects_from_the_last_cursor_and_rereads() {
    let hub = Hub::default();
    set_status(&hub, "VDEF9MW1430B91M0", "dispatched");
    finish_later(&hub, "VDEF9MW1430B91M0", "finished");
    set_mode(&hub, EventsMode::TransientFailure);
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &["--json", "watch", "VDEF9MW1430B91M0", "--timeout", "10"],
        &url,
    )
    .await;
    assert_eq!(err, "");
    // The Task turned terminal while the first stream was open; the reconnect's
    // authoritative re-read must still detect it.
    let decision = decision(&out);
    assert_eq!(decision["outcome"], "terminal");
    assert_eq!(
        decision["terminal"],
        json!([{ "kind":"execution", "id": "VDEF9MW1430B91M0", "status": "finished" }])
    );
    assert_eq!(decision["remaining"], json!([]));

    let cursors: Vec<Option<String>> = hub
        .all()
        .iter()
        .filter(|request| request.path == "/v1/events")
        .map(|request| request.last_event_id.clone())
        .collect();
    assert_eq!(
        cursors.len(),
        2,
        "one retryable failure, one reconnect: {cursors:?}"
    );
    assert_eq!(
        cursors[1],
        Some("100".to_string()),
        "the reconnect must resume from the last delivered event"
    );
    assert!(
        task_reads(&hub, "VDEF9MW1430B91M0") >= 2,
        "the reconnect must re-read authoritative state"
    );
}

#[tokio::test]
async fn targeted_watch_prints_a_human_decision() {
    let hub = Hub::default();
    set_status(&hub, "VDEF9MW1430B91M0", "cancelled");
    let url = start(hub.clone()).await;

    let (out, err) = ok(&["watch", "VDEF9MW1430B91M0"], &url).await;
    assert_eq!(err, "");
    assert!(out.contains("outcome: terminal"), "{out}");
    assert!(
        out.contains("terminal: VDEF9MW1430B91M0 cancelled"),
        "{out}"
    );
    assert!(out.contains("remaining: none"), "{out}");
}

#[tokio::test]
async fn targeted_watch_usage_errors_never_reach_the_hub() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    for args in [
        vec!["watch", "--timeout", "5"],
        vec!["watch", "VDEF9MW1430B91M0", "--cursor", "5"],
        vec!["watch", "VDEF9MW1430B91M0", "--limit", "1"],
        vec!["watch", "VDEF9MW1430B91M0", "VDEF9MW1430B91M0"],
        vec!["watch", "worker:0000000000000000"],
        vec!["watch", "VDEF9MW1430B91M0", "--timeout", "0"],
        vec!["watch", "VDEF9MW1430B91M0", "--timeout", "86401"],
    ] {
        let (code, out, err) = ok_err(&args, &url).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
        assert!(out.is_empty(), "{args:?}: {out}");
    }
    assert!(hub.all().is_empty(), "usage errors never reach the Hub");
}
