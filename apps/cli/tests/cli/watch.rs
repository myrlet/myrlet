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

fn set_event_frames(hub: &Hub, frames: Vec<Value>) {
    *hub.event_frames.lock().unwrap() = Some(frames);
}

fn set_event_delay(hub: &Hub, delay: Duration) {
    *hub.event_delay_ms.lock().unwrap() = Some(delay.as_millis() as u64);
}

fn set_stats_delay(hub: &Hub, delay: Duration) {
    *hub.stats_delay.lock().unwrap() = Some(delay);
}

fn set_inbox_page_delay(hub: &Hub, delay: Duration) {
    *hub.inbox_page_delay.lock().unwrap() = Some(delay);
}

fn set_inbox_page_failures(hub: &Hub, failures: usize) {
    *hub.inbox_page_failures.lock().unwrap() = failures;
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

fn set_fleet_tasks(hub: &Hub, tasks: Vec<Value>) {
    *hub.fleet_tasks.lock().unwrap() = Some(tasks);
}

fn set_fleet_settled_received(hub: &Hub, id: &str, received_at_ms: i64) {
    let mut tasks = hub.fleet_tasks.lock().unwrap();
    let task = tasks
        .as_mut()
        .unwrap()
        .iter_mut()
        .find(|task| task["id"] == id)
        .expect("the fleet fixture has the Task");
    task["rounds"]["settledReceivedAtMs"] = json!(received_at_ms);
}

fn set_round_settled_received(hub: &Hub, id: &str, received_at_ms: i64) {
    hub.round_settled_received_at_ms
        .lock()
        .unwrap()
        .insert(id.to_string(), received_at_ms);
}

fn task_list_reads(hub: &Hub) -> usize {
    hub.all()
        .iter()
        .filter(|request| request.path.split('?').next() == Some("/v1/tasks"))
        .count()
}

fn set_inbox_messages(hub: &Hub, messages: Vec<Value>) {
    *hub.inbox_messages.lock().unwrap() = messages;
}

fn set_chat_messages(hub: &Hub, messages: Vec<Value>) {
    *hub.chat_messages.lock().unwrap() = Some(messages);
}

fn set_spaces(hub: &Hub, spaces: Vec<Value>) {
    *hub.spaces.lock().unwrap() = Some(spaces);
}

fn set_chat_page_size(hub: &Hub, size: usize) {
    *hub.chat_page_size.lock().unwrap() = Some(size);
}

fn set_chat_page_failures(hub: &Hub, failures: usize) {
    *hub.chat_page_failures.lock().unwrap() = failures;
}

fn set_chat_page_delay(hub: &Hub, delay: Duration) {
    *hub.chat_page_delay.lock().unwrap() = Some(delay);
}

fn set_chat_delay(hub: &Hub, delay: Duration) {
    *hub.chat_delay.lock().unwrap() = Some(delay);
}

fn set_workers(hub: &Hub, workers: Vec<Value>) {
    *hub.workers.lock().unwrap() = Some(workers);
}

fn set_terminal_at_ms(hub: &Hub, id: &str, terminal_at_ms: i64) {
    hub.task_terminal_at_ms
        .lock()
        .unwrap()
        .insert(id.to_string(), terminal_at_ms);
}

fn set_archived_at_ms(hub: &Hub, id: &str, archived_at_ms: i64) {
    hub.task_archived_at_ms
        .lock()
        .unwrap()
        .insert(id.to_string(), archived_at_ms);
}

fn chat_reads(hub: &Hub, space: &str) -> usize {
    let path = format!("/v1/spaces/{space}/messages");
    hub.all()
        .iter()
        .filter(|request| request.path.split('?').next() == Some(path.as_str()))
        .count()
}

fn worker_reads(hub: &Hub) -> usize {
    hub.all()
        .iter()
        .filter(|request| request.path == "/v1/workers")
        .count()
}

fn chat_message(id: &str, space_id: &str, created_at_ms: i64, mentions: &[&str]) -> Value {
    json!({
        "id": id,
        "spaceId": space_id,
        "senderKind": "task",
        "senderWorkerId": "0000000000000000",
        "taskId": "R1DX502S605EFK24",
        "markdown": "attention fixture",
        "createdAtMs": created_at_ms,
        "mentions": mentions,
        "deliveries": [],
        "inInbox": false,
        "visibility": "space"
    })
}

fn worker_entry(worker_id: &str, online: bool, approval: &str) -> Value {
    let mut worker = worker_value();
    worker["workerId"] = json!(worker_id);
    worker["online"] = json!(online);
    worker["approval"] = json!(approval);
    worker
}

fn inbox_reads(hub: &Hub) -> usize {
    hub.all()
        .iter()
        .filter(|request| request.path.split('?').next() == Some("/v1/inbox"))
        .count()
}

fn stats_reads(hub: &Hub) -> usize {
    hub.all()
        .iter()
        .filter(|request| request.path == "/v1/stats")
        .count()
}

/// Targeted stdout carries exactly one compact decision object; nothing else leaks.
fn parse_decision(out: &str) -> Value {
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
    set_status(&hub, "B1HVFTVC1MGC2PSK", "running");
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &["--json", "watch", "VDEF9MW1430B91M0", "B1HVFTVC1MGC2PSK"],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "terminal");
    assert_eq!(
        decision["terminal"],
        json!([{ "kind":"execution", "id": "VDEF9MW1430B91M0", "status": "finished" }])
    );
    assert_eq!(decision["remaining"], json!(["B1HVFTVC1MGC2PSK"]));

    assert_eq!(task_reads(&hub, "VDEF9MW1430B91M0"), 1);
    assert_eq!(event_requests(&hub), 0);
}

#[tokio::test]
async fn authoritative_poll_observes_a_later_terminal_state_without_sse() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let id = "VDEF9MW1430B91M0";
    set_status(&hub, id, "running");
    let args = ["--json", "watch", id, "--timeout", "4"];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while task_reads(&hub, id) == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_status(&hub, id, "finished");
    });
    assert_eq!(parse_decision(&result.0)["terminal"][0]["id"], id);
    assert!(task_reads(&hub, id) >= 2);
    assert_eq!(event_requests(&hub), 0);
}

#[tokio::test]
async fn a_slow_first_read_does_not_starve_a_later_terminal_target() {
    let hub = Hub::default();
    let slow = "VDEF9MW1430B91M0";
    let terminal = "B1HVFTVC1MGC2PSK";
    set_status(&hub, slow, "running");
    set_status(&hub, terminal, "finished");
    delay_task_read(&hub, slow, Duration::from_secs(5));
    let url = start(hub.clone()).await;

    let started = Instant::now();
    let (out, err) = ok(&["--json", "watch", slow, terminal, "--timeout", "4"], &url).await;
    assert_eq!(err, "");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "the later target must be read within the bounded polling round"
    );
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "terminal");
    assert_eq!(decision["terminal"][0]["id"], terminal);
    assert_eq!(decision["remaining"], json!([slow]));
    assert_eq!(task_reads(&hub, terminal), 1);
}

#[tokio::test]
async fn a_slow_first_read_does_not_hide_a_later_fatal_error() {
    let hub = Hub::default();
    let slow = "VDEF9MW1430B91M0";
    let forbidden = "XAMSBNKJDRW852FN";
    delay_task_read(&hub, slow, Duration::from_secs(5));
    hub.forbidden_tasks
        .lock()
        .unwrap()
        .insert(forbidden.to_string());
    let url = start(hub.clone()).await;

    let started = Instant::now();
    let (code, out, err) = run(
        &["--json", "watch", slow, forbidden, "--timeout", "4"],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(out.is_empty(), "{out}");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "the fatal target must be read within the bounded polling round"
    );
    assert!(err.contains("403"), "{err}");
    assert_eq!(task_reads(&hub, forbidden), 1);
}

#[tokio::test]
async fn a_retryable_failure_does_not_starve_other_targets() {
    let hub = Hub::default();
    let healthy = "VDEF9MW1430B91M0";
    let offline = "B1HVFTVC1MGC2PSK";
    set_status(&hub, healthy, "running");
    hub.unavailable_tasks.lock().unwrap().insert(offline.into());
    let url = start(hub.clone()).await;
    let args = ["--json", "watch", healthy, offline, "--timeout", "4"];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while task_reads(&hub, offline) == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        set_status(&hub, healthy, "finished");
    });
    let decision = parse_decision(&result.0);
    assert_eq!(decision["terminal"][0]["id"], healthy);
    assert_eq!(decision["remaining"], json!([offline]));
}

#[tokio::test]
async fn an_explicit_timeout_exits_8_and_reports_outstanding_targets() {
    let hub = Hub::default();
    set_status(&hub, "VDEF9MW1430B91M0", "running");
    set_status(&hub, "B1HVFTVC1MGC2PSK", "queued");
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
    let decision = parse_decision(&out);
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
async fn a_later_read_timeout_keeps_an_already_confirmed_terminal_target() {
    let hub = Hub::default();
    set_status(&hub, "VDEF9MW1430B91M0", "finished");
    set_status(&hub, "B1HVFTVC1MGC2PSK", "running");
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
    let decision = parse_decision(&out);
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
    set_status(&hub, "VDEF9MW1430B91M0", "running");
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
    let decision = parse_decision(&out);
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
        vec!["watch", "--limit", "1", "--until", "idle"],
        vec!["watch", "VDEF9MW1430B91M0", "--until", "running"],
        vec!["watch", "VDEF9MW1430B91M0", "--round", "0"],
        vec!["watch", "--until", "settled", "--round", "1"],
        vec!["watch", "--until", "inbox", "VDEF9MW1430B91M0"],
        vec!["watch", "--until", "any", "VDEF9MW1430B91M0"],
        vec!["watch", "--until", "attention", "VDEF9MW1430B91M0"],
        vec!["watch", "--space", "myrlet"],
        vec!["watch", "--until", "settled", "--space", "myrlet"],
        vec![
            "watch",
            "--after",
            "100:msg_00000000000000000000000000000001",
        ],
        vec![
            "watch",
            "--until",
            "settled",
            "--after",
            "100:msg_00000000000000000000000000000001",
        ],
        vec!["watch", "--until", "inbox", "--after", "not-a-cursor"],
        vec!["watch", "--after-event", "1", "--until", "inbox"],
        vec!["watch", "--after-event", "1", "--until", "idle"],
        vec!["watch", "--after-event", "1", "--round", "1"],
        vec!["watch", "VDEF9MW1430B91M0", "--after-event", "1"],
        vec!["watch", "--after-event", "-1"],
        vec!["watch", "--after-event", "abc"],
        vec!["watch", "--epoch", "epoch-old"],
        vec!["watch", "--epoch", "epoch-old", "--until", "attention"],
        vec!["watch", "--after-event", "1", "--epoch", ""],
        vec![
            "watch",
            "VDEF9MW1430B91M0",
            "--round",
            "2",
            "--until",
            "idle",
        ],
    ] {
        let (code, out, err) = ok_err(&args, &url).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
        assert!(out.is_empty(), "{args:?}: {out}");
    }
    assert!(hub.all().is_empty(), "usage errors never reach the Hub");
}

#[tokio::test]
async fn until_idle_waits_for_an_actionable_idle_only() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    // A running Task is not idle, so the wait must keep polling until the status changes.
    set_status(&hub, id, "running");
    let url = start(hub.clone()).await;
    let args = ["--json", "watch", id, "--until", "idle", "--timeout", "4"];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while task_reads(&hub, id) == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_status(&hub, id, "idle");
    });
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "idle");
    assert_eq!(
        decision["terminal"],
        json!([{ "kind":"execution", "id": id, "status": "idle" }])
    );
}

#[tokio::test]
async fn an_open_round_never_satisfies_a_round_wait() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    // Round 2 is open, so the wait must time out rather than report success.
    hub.open_rounds
        .lock()
        .unwrap()
        .entry(id.to_string())
        .or_default()
        .insert(2);
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &["--json", "watch", id, "--round", "2", "--timeout", "1"],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    assert_eq!(parse_decision(&out)["outcome"], "timeout");
}

#[tokio::test]
async fn a_round_that_can_no_longer_settle_is_unavailable() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    // The Task is terminal and its claim is released, so no later report can settle Round 9.
    set_status(&hub, id, "cancelled");
    hub.released_claims.lock().unwrap().insert(id.into());
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &["--json", "watch", id, "--round", "9", "--timeout", "5"],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "unavailable", "{out}");
    assert_eq!(decision["remaining"], json!([id]));
}

#[tokio::test]
async fn a_cancelled_task_with_a_protected_claim_keeps_waiting_for_its_round() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    // Cancellation is terminal immediately, but this claim still protects the Slot until the
    // Worker proves termination. Work accepted before cancellation may still settle a Round,
    // so the wait stays honest instead of declaring the Round impossible.
    set_status(&hub, id, "cancelled");
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &["--json", "watch", id, "--round", "9", "--timeout", "1"],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    assert_eq!(parse_decision(&out)["outcome"], "timeout");
}

#[tokio::test]
async fn a_failed_task_with_a_protected_claim_cannot_settle_or_start_another_round() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    // A failed Task retains its claim until Finish, but its latest Round already settled
    // and it can never start or settle another Round.
    set_status(&hub, id, "failed");
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &["--json", "watch", id, "--round", "9", "--timeout", "5"],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "unavailable", "{out}");
    assert_eq!(decision["remaining"], json!([id]));

    let (code, out, err) = run(
        &[
            "--json",
            "watch",
            id,
            "--until",
            "settled",
            "--timeout",
            "5",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "unavailable", "{out}");
    assert_eq!(decision["remaining"], json!([id]));
}

#[tokio::test]
async fn round_watch_distinguishes_settled_and_not_yet_observed() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    let url = start(hub.clone()).await;

    // An already settled Round returns from one authoritative Round read without reading the
    // Task's status, so a previous idle can never be mistaken for the requested Round.
    let (out, err) = ok(&["--json", "watch", id, "--round", "1"], &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{ "id": id, "round": 1 }]));
    assert_eq!(
        task_reads(&hub, id),
        0,
        "a Round wait reads Rounds, not status"
    );
    assert_eq!(
        hub.all().pop().unwrap().path,
        format!("/v1/tasks/{id}/rounds/1")
    );

    // A Round the Hub has not observed keeps waiting instead of failing.
    set_status(&hub, id, "idle");
    let (code, out, err) = run(
        &["--json", "watch", id, "--round", "9", "--timeout", "1"],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert!(hub
        .all()
        .iter()
        .any(|request| request.path == format!("/v1/tasks/{id}/rounds/9")));
}

#[tokio::test]
async fn targeted_watch_bounds_concurrent_task_reads() {
    let hub = Hub::default();
    let targets: Vec<String> = (0..24).map(|index| format!("WATCH{index:011}")).collect();
    for id in &targets[..targets.len() - 1] {
        set_status(&hub, id, "running");
    }
    let terminal = targets.last().unwrap();
    set_status(&hub, terminal, "finished");
    for id in &targets {
        delay_task_read(&hub, id, Duration::from_millis(80));
    }
    let url = start(hub.clone()).await;
    let mut args: Vec<&str> = vec!["--json", "watch"];
    args.extend(targets.iter().map(String::as_str));

    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "terminal");
    assert_eq!(decision["terminal"][0]["id"], terminal.as_str());
    assert_eq!(
        decision["remaining"],
        json!(targets[..targets.len() - 1]
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()),
        "argument order is preserved"
    );
    let peak = *hub.task_reads_max_in_flight.lock().unwrap();
    assert!(peak > 1, "healthy targets still poll concurrently: {peak}");
    assert!(peak <= 8, "aggregate request fan-out is bounded: {peak}");
}

#[tokio::test]
async fn a_slow_concurrency_window_does_not_starve_a_later_terminal_target() {
    let hub = Hub::default();
    let targets: Vec<String> = (0..9).map(|index| format!("WATCH{index:011}")).collect();
    for id in &targets[..8] {
        set_status(&hub, id, "running");
        delay_task_read(&hub, id, Duration::from_secs(5));
    }
    let terminal = targets.last().unwrap();
    set_status(&hub, terminal, "finished");
    let url = start(hub.clone()).await;
    let mut args: Vec<&str> = vec!["--json", "watch", "--timeout", "4"];
    args.extend(targets.iter().map(String::as_str));

    let started = Instant::now();
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "the later target is read once a bounded read finishes"
    );
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "terminal");
    assert_eq!(decision["terminal"][0]["id"], terminal.as_str());
    assert_eq!(decision["remaining"].as_array().unwrap().len(), 8);
}

#[tokio::test]
async fn targeted_watch_rejects_more_targets_than_the_bound_before_contacting_the_hub() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let targets: Vec<String> = (0..65).map(|index| format!("WATCH{index:011}")).collect();
    let mut args: Vec<&str> = vec!["watch"];
    args.extend(targets.iter().map(String::as_str));

    let (code, out, err) = ok_err(&args, &url).await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(out.is_empty(), "{out}");
    assert!(err.contains("64"), "{err}");
    assert!(
        hub.all().is_empty(),
        "a usage error never starts a Hub request"
    );
}

#[tokio::test]
async fn fleet_idle_wakes_when_any_task_becomes_actionable_idle() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    let other = "B1HVFTVC1MGC2PSK";
    set_status(&hub, id, "idle");
    set_status(&hub, other, "running");
    set_fleet_tasks(
        &hub,
        vec![
            fleet_task_summary(id, "running", false, 0, 1),
            fleet_task_summary(other, "running", false, 0, 1),
        ],
    );
    let url = start(hub.clone()).await;
    let args = ["--json", "watch", "--until", "idle", "--timeout", "4"];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while task_list_reads(&hub) == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_fleet_tasks(
            &hub,
            vec![
                fleet_task_summary(id, "idle", true, 1, 1),
                fleet_task_summary(other, "running", false, 0, 1),
            ],
        );
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "idle");
    assert_eq!(
        decision["terminal"],
        json!([{ "kind": "execution", "id": id, "status": "idle" }])
    );
    assert_eq!(decision["remaining"], json!([]));
    assert_eq!(
        task_reads(&hub, id),
        1,
        "the candidate is re-read authoritatively"
    );
    assert_eq!(event_requests(&hub), 0);
}

#[tokio::test]
async fn fleet_round_wakes_when_any_task_settles_the_named_round() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    set_fleet_tasks(&hub, vec![fleet_task_summary(id, "idle", true, 1, 1)]);
    let url = start(hub.clone()).await;

    let (out, err) = ok(&["--json", "watch", "--round", "1", "--timeout", "4"], &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{ "id": id, "round": 1 }]));
    assert_eq!(decision["remaining"], json!([]));
    assert_eq!(
        hub.all().pop().unwrap().path,
        format!("/v1/tasks/{id}/rounds/1")
    );
    assert_eq!(event_requests(&hub), 0);
}

#[tokio::test]
async fn fleet_settled_ignores_rounds_already_settled_and_wakes_on_a_new_one() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    set_status(&hub, id, "running");
    set_fleet_tasks(&hub, vec![fleet_task_summary(id, "running", false, 0, 1)]);
    let url = start(hub.clone()).await;
    let args = ["--json", "watch", "--until", "settled", "--timeout", "4"];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while task_list_reads(&hub) == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        hub.task_settled.lock().unwrap().insert(id.to_string(), 1);
        set_fleet_tasks(&hub, vec![fleet_task_summary(id, "idle", true, 1, 1)]);
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{ "id": id, "round": 1 }]));
    assert_eq!(decision["remaining"], json!([]));

    // A Round that was already settled on entry is the baseline, not a wake-up.
    set_status(&hub, id, "idle");
    let (code, out, err) = run(
        &["--json", "watch", "--until", "settled", "--timeout", "1"],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["terminal"], json!([]));
    assert_eq!(decision["remaining"], json!([]));
}

#[tokio::test]
async fn targeted_settled_wakes_when_a_new_round_settles() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    set_status(&hub, id, "running");
    hub.task_settled.lock().unwrap().insert(id.to_string(), 1);
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        id,
        "--until",
        "settled",
        "--timeout",
        "4",
    ];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while task_reads(&hub, id) == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        hub.task_settled.lock().unwrap().insert(id.to_string(), 2);
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{ "id": id, "round": 2 }]));
    assert_eq!(decision["remaining"], json!([]));
}

#[tokio::test]
async fn inbox_watch_wakes_only_for_a_message_newer_than_the_cursor() {
    let hub = Hub::default();
    let old_id = "msg_00000000000000000000000000000001";
    let new_id = "msg_00000000000000000000000000000002";
    set_inbox_messages(&hub, vec![inbox_message(old_id, 100, "old note")]);
    let url = start(hub.clone()).await;
    let old_cursor = format!("100:{old_id}");

    // An older message does not satisfy a wait after the newest cursor.
    let args = [
        "--json",
        "watch",
        "--until",
        "inbox",
        "--after",
        old_cursor.as_str(),
        "--timeout",
        "1",
    ];
    let (code, out, err) = run(&args, Some(&url), Some("admin-token")).await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["terminal"], json!([]));
    assert_eq!(decision["remaining"], json!([]));
    assert_eq!(decision["inboxCursor"], old_cursor.as_str());
    assert!(decision.get("messages").is_none(), "{out}");

    // A message created after the cursor immediately wakes one decision object.
    hub.inbox_messages
        .lock()
        .unwrap()
        .insert(0, inbox_message(new_id, 200, "new note"));
    let args = [
        "--json",
        "watch",
        "--until",
        "inbox",
        "--after",
        old_cursor.as_str(),
        "--timeout",
        "4",
    ];
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "inbox");
    assert_eq!(decision["terminal"], json!([]));
    assert_eq!(decision["remaining"], json!([]));
    assert_eq!(
        decision["messages"],
        json!([{
            "id": new_id,
            "senderWorkerId": "0000000000000000",
            "taskId": "VDEF9MW1430B91M0",
            "createdAtMs": 200
        }])
    );
    assert_eq!(decision["inboxCursor"], format!("200:{new_id}"));
    assert_eq!(inbox_reads(&hub), 2);
}

#[tokio::test]
async fn inbox_watch_without_after_waits_for_a_new_message_after_its_baseline() {
    let hub = Hub::default();
    let old_id = "msg_00000000000000000000000000000003";
    let new_id = "msg_00000000000000000000000000000004";
    set_inbox_messages(&hub, vec![inbox_message(old_id, 300, "already here")]);
    let url = start(hub.clone()).await;
    let args = ["--json", "watch", "--until", "inbox", "--timeout", "4"];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while inbox_reads(&hub) == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        hub.inbox_messages
            .lock()
            .unwrap()
            .insert(0, inbox_message(new_id, 400, "new note"));
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "inbox");
    let messages = decision["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1, "{decision}");
    assert_eq!(messages[0]["id"], new_id);
    assert_eq!(decision["inboxCursor"], format!("400:{new_id}"));
}

#[tokio::test]
async fn inbox_watch_collects_all_new_messages_across_byte_shortened_pages() {
    let hub = Hub::default();
    let ids: Vec<String> = (1..=6).map(|n| format!("msg_{n:032x}")).collect();
    // Newest first: message 6 down to the supplied cursor message 1.
    let messages: Vec<Value> = ids
        .iter()
        .enumerate()
        .rev()
        .map(|(index, id)| inbox_message(id, 100 * (index as i64 + 1), "note"))
        .collect();
    set_inbox_messages(&hub, messages);
    // Simulate a byte-shortened page: only two messages per page despite limit 50.
    *hub.inbox_page_size.lock().unwrap() = Some(2);
    let url = start(hub.clone()).await;
    let old_cursor = format!("100:{}", ids[0]);
    let args = [
        "--json",
        "watch",
        "--until",
        "inbox",
        "--after",
        old_cursor.as_str(),
        "--timeout",
        "4",
    ];
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "inbox");
    let returned: Vec<&str> = decision["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        returned,
        ids[1..]
            .iter()
            .rev()
            .map(String::as_str)
            .collect::<Vec<_>>()
    );
    assert_eq!(decision["inboxCursor"], format!("600:{}", ids[5]));
    assert_eq!(inbox_reads(&hub), 3);
}

#[tokio::test]
async fn any_watch_wakes_on_a_new_inbox_message_with_the_fleet_unchanged() {
    let hub = Hub::default();
    let old_id = "msg_00000000000000000000000000000005";
    let new_id = "msg_00000000000000000000000000000006";
    set_fleet_tasks(&hub, Vec::new());
    set_inbox_messages(&hub, vec![inbox_message(old_id, 500, "old note")]);
    let url = start(hub.clone()).await;
    let old_cursor = format!("500:{old_id}");
    let args = [
        "--json",
        "watch",
        "--until",
        "any",
        "--after",
        old_cursor.as_str(),
        "--timeout",
        "4",
    ];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while inbox_reads(&hub) == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        hub.inbox_messages
            .lock()
            .unwrap()
            .insert(0, inbox_message(new_id, 600, "new note"));
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "any");
    assert_eq!(decision["terminal"], json!([]));
    assert_eq!(decision["messages"][0]["id"], new_id);
    assert_eq!(decision["inboxCursor"], format!("600:{new_id}"));
    assert_eq!(decision["remaining"], json!([]));
}

#[tokio::test]
async fn targeted_round_wait_keeps_worker_clock_boundary() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    // Worker time is far behind the Hub's wall clock; the exact Round wait still observes
    // the Worker-observed end boundary and does not consult a Hub watermark.
    hub.round_ended_at_ms
        .lock()
        .unwrap()
        .insert(id.to_string(), 1);
    let url = start(hub.clone()).await;

    let (out, err) = ok(&["--json", "watch", id, "--round", "1"], &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{ "id": id, "round": 1 }]));
    assert_eq!(task_reads(&hub, id), 0);
}

#[tokio::test]
async fn settled_watch_closing_task_settling_during_baseline_scan_wakes() {
    let hub = Hub::default();
    let first = "VDEF9MW1430B91M0";
    let later = "B1HVFTVC1MGC2PSK";
    set_fleet_tasks(
        &hub,
        vec![
            fleet_task_summary(first, "running", false, 0, 1),
            fleet_task_summary(later, "closing", false, 0, 1),
        ],
    );
    *hub.fleet_page_size.lock().unwrap() = Some(1);
    *hub.fleet_page_delay.lock().unwrap() = Some(Duration::from_millis(800));
    *hub.stats_generated_at_ms.lock().unwrap() = Some(500);
    let url = start(hub.clone()).await;
    let args = ["--json", "watch", "--until", "settled", "--timeout", "5"];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while task_list_reads(&hub) < 2 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        hub.task_settled
            .lock()
            .unwrap()
            .insert(later.to_string(), 1);
        set_round_settled_received(&hub, later, 600);
        let mut tasks = hub.fleet_tasks.lock().unwrap().clone().unwrap();
        for task in &mut tasks {
            if task["id"] == later {
                // A closing Task's settlement does not refresh `updatedAtMs`; only the Hub
                // receipt timestamp records that the new settlement happened after the wait.
                task["rounds"]["settled"] = json!(1);
                task["rounds"]["observed"] = json!(1);
                task["rounds"]["current"] = Value::Null;
                task["rounds"]["settledReceivedAtMs"] = json!(600);
            }
        }
        *hub.fleet_tasks.lock().unwrap() = Some(tasks);
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{ "id": later, "round": 1 }]));
    assert_eq!(decision["remaining"], json!([]));
}

#[tokio::test]
async fn fleet_settled_wakes_for_new_settlement_with_worker_clock_behind_hub() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    // The settlement was accepted by the Hub after the wait began (receipt 600 >= 500),
    // while the Worker clock reported an old end time (100).
    let mut summary = fleet_task_summary(id, "idle", true, 1, 1);
    summary["updatedAtMs"] = json!(600);
    set_fleet_tasks(&hub, vec![summary]);
    set_fleet_settled_received(&hub, id, 600);
    *hub.stats_generated_at_ms.lock().unwrap() = Some(500);
    hub.round_ended_at_ms
        .lock()
        .unwrap()
        .insert(id.to_string(), 100);
    set_round_settled_received(&hub, id, 600);
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &["--json", "watch", "--until", "settled", "--timeout", "2"],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{ "id": id, "round": 1 }]));
    assert_eq!(decision["remaining"], json!([]));
}

#[tokio::test]
async fn fleet_settled_excludes_historical_round_with_worker_clock_ahead() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    // Round 1 settled before the wait (Hub receipt 300 < watermark 500), and a later
    // Hub-stamped Task update (updatedAtMs 700) moved past the watermark. The Worker clock
    // is ahead (endedAtMs 900), but the historical Hub receipt must keep it excluded.
    let mut summary = fleet_task_summary(id, "running", false, 1, 2);
    summary["updatedAtMs"] = json!(700);
    set_fleet_tasks(&hub, vec![summary]);
    set_fleet_settled_received(&hub, id, 300);
    *hub.stats_generated_at_ms.lock().unwrap() = Some(500);
    hub.round_ended_at_ms
        .lock()
        .unwrap()
        .insert(id.to_string(), 900);
    set_round_settled_received(&hub, id, 300);
    // A later Begin could refresh the Task row, but no new Round settles during this wait.
    hub.open_rounds
        .lock()
        .unwrap()
        .insert(id.to_string(), [2].into_iter().collect());
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &["--json", "watch", "--until", "settled", "--timeout", "1"],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["terminal"], json!([]));
}

#[tokio::test]
async fn any_watch_keeps_completed_fleet_scan_while_inbox_paginates() {
    let hub = Hub::default();
    let ids: Vec<String> = (1..=6).map(|n| format!("msg_{n:032x}")).collect();
    let messages: Vec<Value> = ids
        .iter()
        .enumerate()
        .rev()
        .map(|(index, id)| inbox_message(id, 100 * (index as i64 + 1), "note"))
        .collect();
    set_inbox_messages(&hub, messages);
    *hub.inbox_page_size.lock().unwrap() = Some(2);
    set_fleet_tasks(&hub, Vec::new());
    *hub.stats_generated_at_ms.lock().unwrap() = Some(500);
    let url = start(hub.clone()).await;
    let old_cursor = format!("100:{}", ids[0]);
    let args = [
        "--json",
        "watch",
        "--until",
        "any",
        "--after",
        old_cursor.as_str(),
        "--timeout",
        "4",
    ];
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "any");
    assert_eq!(decision["messages"].as_array().unwrap().len(), 5);
    assert_eq!(decision["inboxCursor"], format!("600:{}", ids[5]));
    assert_eq!(
        task_list_reads(&hub),
        1,
        "the completed fleet scan must not restart for each Inbox page"
    );
}

#[tokio::test]
async fn settled_watch_retries_transient_round_read_during_baseline() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    let mut summary = fleet_task_summary(id, "starting", false, 1, 1);
    summary["updatedAtMs"] = json!(4000);
    summary["rounds"]["settledReceivedAtMs"] = json!(4000);
    set_fleet_tasks(&hub, vec![summary]);
    *hub.stats_generated_at_ms.lock().unwrap() = Some(3000);
    set_round_settled_received(&hub, id, 4000);
    hub.round_failures.lock().unwrap().insert(id.to_string(), 1);
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &["--json", "watch", "--until", "settled", "--timeout", "2"],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{ "id": id, "round": 1 }]));
    let reads = hub
        .all()
        .iter()
        .filter(|request| request.path == format!("/v1/tasks/{id}/rounds/1"))
        .count();
    assert_eq!(
        reads, 2,
        "the pending watermark check must re-read the Round"
    );
}

#[tokio::test]
async fn settled_watch_preserves_confirmed_match_when_later_baseline_read_times_out() {
    let hub = Hub::default();
    let first = "VDEF9MW1430B91M0";
    let slow = "B1HVFTVC1MGC2PSK";
    let mut first_summary = fleet_task_summary(first, "idle", true, 1, 1);
    first_summary["updatedAtMs"] = json!(600);
    let mut slow_summary = fleet_task_summary(slow, "idle", true, 1, 1);
    slow_summary["updatedAtMs"] = json!(600);
    set_fleet_tasks(&hub, vec![first_summary, slow_summary]);
    set_fleet_settled_received(&hub, first, 600);
    set_fleet_settled_received(&hub, slow, 600);
    *hub.stats_generated_at_ms.lock().unwrap() = Some(500);
    set_round_settled_received(&hub, first, 600);
    set_round_settled_received(&hub, slow, 600);
    hub.round_delays
        .lock()
        .unwrap()
        .insert(slow.to_string(), Duration::from_secs(5));
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &["--json", "watch", "--until", "settled", "--timeout", "1"],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{ "id": first, "round": 1 }]));
}

#[tokio::test]
async fn any_watch_preserves_completed_inbox_result_when_baseline_read_times_out() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    let old_id = "msg_00000000000000000000000000000007";
    let new_id = "msg_00000000000000000000000000000008";
    let mut summary = fleet_task_summary(id, "idle", true, 1, 1);
    summary["updatedAtMs"] = json!(600);
    set_fleet_tasks(&hub, vec![summary]);
    set_fleet_settled_received(&hub, id, 600);
    set_round_settled_received(&hub, id, 600);
    set_inbox_messages(
        &hub,
        vec![
            inbox_message(new_id, 200, "new note"),
            inbox_message(old_id, 100, "old note"),
        ],
    );
    *hub.stats_generated_at_ms.lock().unwrap() = Some(500);
    hub.round_delays
        .lock()
        .unwrap()
        .insert(id.to_string(), Duration::from_secs(5));
    let url = start(hub.clone()).await;
    let old_cursor = format!("100:{old_id}");
    let args = [
        "--json",
        "watch",
        "--until",
        "any",
        "--after",
        old_cursor.as_str(),
        "--timeout",
        "1",
    ];
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "any");
    assert_eq!(decision["terminal"], json!([]));
    assert_eq!(decision["messages"][0]["id"], new_id);
    assert_eq!(decision["inboxCursor"], format!("200:{new_id}"));
}

#[tokio::test]
async fn inbox_watch_preserves_confirmed_messages_and_cursor_when_deadline_hits_pagination() {
    let hub = Hub::default();
    let ids: Vec<String> = (1..=6).map(|n| format!("msg_{n:032x}")).collect();
    let messages: Vec<Value> = ids
        .iter()
        .enumerate()
        .rev()
        .map(|(index, id)| inbox_message(id, 100 * (index as i64 + 1), "note"))
        .collect();
    set_inbox_messages(&hub, messages);
    *hub.inbox_page_size.lock().unwrap() = Some(2);
    *hub.inbox_page_delay.lock().unwrap() = Some(Duration::from_secs(5));
    let url = start(hub.clone()).await;
    let old_cursor = format!("100:{}", ids[0]);
    let args = [
        "--json",
        "watch",
        "--until",
        "inbox",
        "--after",
        old_cursor.as_str(),
        "--timeout",
        "1",
    ];
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "inbox");
    let returned: Vec<&str> = decision["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(returned, vec![ids[5].as_str(), ids[4].as_str()]);
    assert_eq!(
        decision["inboxCursor"], old_cursor,
        "the cursor must not advance past unscanned pages"
    );

    // Replaying with the retained cursor recovers every newer message; duplicates of the
    // already-confirmed prefix are acceptable, gaps are not.
    *hub.inbox_page_delay.lock().unwrap() = None;
    let replay_args = [
        "--json",
        "watch",
        "--until",
        "inbox",
        "--after",
        old_cursor.as_str(),
        "--timeout",
        "4",
    ];
    let (out, err) = ok(&replay_args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "inbox");
    let returned: Vec<&str> = decision["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        returned,
        ids[1..]
            .iter()
            .rev()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        "the replay after a partial deadline must not skip unscanned messages"
    );
    assert_eq!(decision["inboxCursor"], format!("600:{}", ids[5]));
}

#[tokio::test]
async fn any_watch_preserves_confirmed_inbox_messages_when_deadline_hits_pagination() {
    let hub = Hub::default();
    let ids: Vec<String> = (1..=6).map(|n| format!("msg_{n:032x}")).collect();
    let messages: Vec<Value> = ids
        .iter()
        .enumerate()
        .rev()
        .map(|(index, id)| inbox_message(id, 100 * (index as i64 + 1), "note"))
        .collect();
    set_inbox_messages(&hub, messages);
    *hub.inbox_page_size.lock().unwrap() = Some(2);
    *hub.inbox_page_delay.lock().unwrap() = Some(Duration::from_secs(5));
    set_fleet_tasks(&hub, Vec::new());
    *hub.stats_generated_at_ms.lock().unwrap() = Some(500);
    let url = start(hub.clone()).await;
    let old_cursor = format!("100:{}", ids[0]);
    let args = [
        "--json",
        "watch",
        "--until",
        "any",
        "--after",
        old_cursor.as_str(),
        "--timeout",
        "1",
    ];
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "any");
    let returned: Vec<&str> = decision["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(returned, vec![ids[5].as_str(), ids[4].as_str()]);
    assert_eq!(
        decision["inboxCursor"], old_cursor,
        "the cursor must not advance past unscanned pages"
    );

    *hub.inbox_page_delay.lock().unwrap() = None;
    let replay_args = [
        "--json",
        "watch",
        "--until",
        "any",
        "--after",
        old_cursor.as_str(),
        "--timeout",
        "4",
    ];
    let (out, err) = ok(&replay_args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "any");
    let returned: Vec<&str> = decision["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        returned,
        ids[1..]
            .iter()
            .rev()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        "the replay after a partial deadline must not skip unscanned messages"
    );
    assert_eq!(decision["inboxCursor"], format!("600:{}", ids[5]));
}

#[tokio::test]
async fn fleet_watch_returns_a_page_one_match_before_a_slow_later_page_deadline() {
    let hub = Hub::default();
    let matched = "VDEF9MW1430B91M0";
    let slow = "B1HVFTVC1MGC2PSK";
    set_status(&hub, matched, "idle");
    set_fleet_tasks(
        &hub,
        vec![
            fleet_task_summary(matched, "idle", true, 0, 1),
            fleet_task_summary(slow, "running", false, 0, 1),
        ],
    );
    *hub.fleet_page_size.lock().unwrap() = Some(1);
    *hub.fleet_page_delay.lock().unwrap() = Some(Duration::from_secs(5));
    let url = start(hub.clone()).await;

    let started = Instant::now();
    let (out, err) = ok(
        &["--json", "watch", "--until", "idle", "--timeout", "2"],
        &url,
    )
    .await;
    assert_eq!(err, "");
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "page one must not wait for a delayed later page"
    );
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "idle");
    assert_eq!(
        decision["terminal"],
        json!([{ "kind": "execution", "id": matched, "status": "idle" }])
    );
    assert_eq!(task_list_reads(&hub), 1, "the delayed page is never needed");
}

#[tokio::test]
async fn combined_watch_returns_a_page_one_round_match_before_a_slow_later_page_deadline() {
    let hub = Hub::default();
    let matched = "VDEF9MW1430B91M0";
    let slow = "B1HVFTVC1MGC2PSK";
    let mut matched_summary = fleet_task_summary(matched, "idle", true, 1, 1);
    matched_summary["updatedAtMs"] = json!(600);
    let mut slow_summary = fleet_task_summary(slow, "running", false, 0, 1);
    slow_summary["updatedAtMs"] = json!(600);
    set_fleet_tasks(&hub, vec![matched_summary, slow_summary]);
    set_fleet_settled_received(&hub, matched, 600);
    set_round_settled_received(&hub, matched, 600);
    *hub.fleet_page_size.lock().unwrap() = Some(1);
    *hub.fleet_page_delay.lock().unwrap() = Some(Duration::from_secs(5));
    *hub.stats_generated_at_ms.lock().unwrap() = Some(500);
    let url = start(hub.clone()).await;

    let started = Instant::now();
    let (out, err) = ok(
        &["--json", "watch", "--until", "any", "--timeout", "2"],
        &url,
    )
    .await;
    assert_eq!(err, "");
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "page one must not wait for a delayed later page"
    );
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "any");
    assert_eq!(decision["terminal"], json!([{ "id": matched, "round": 1 }]));
    assert_eq!(task_list_reads(&hub), 1, "the delayed page is never needed");
}

#[tokio::test]
async fn any_watch_wakes_on_a_new_fleet_round_settlement() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    set_status(&hub, id, "running");
    set_fleet_tasks(&hub, vec![fleet_task_summary(id, "running", false, 0, 1)]);
    let url = start(hub.clone()).await;
    let args = ["--json", "watch", "--until", "any", "--timeout", "4"];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while task_list_reads(&hub) == 0 || inbox_reads(&hub) == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        hub.task_settled.lock().unwrap().insert(id.to_string(), 1);
        set_fleet_tasks(&hub, vec![fleet_task_summary(id, "idle", true, 1, 1)]);
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "any");
    assert_eq!(decision["terminal"], json!([{ "id": id, "round": 1 }]));
    assert_eq!(decision["remaining"], json!([]));
    assert!(decision.get("messages").is_none(), "{decision}");
}

#[tokio::test]
async fn inbox_watch_retries_a_failed_later_page_without_skipping_messages() {
    let hub = Hub::default();
    let ids: Vec<String> = (1..=6).map(|n| format!("msg_{n:032x}")).collect();
    let messages: Vec<Value> = ids
        .iter()
        .enumerate()
        .rev()
        .map(|(index, id)| inbox_message(id, 100 * (index as i64 + 1), "note"))
        .collect();
    set_inbox_messages(&hub, messages);
    *hub.inbox_page_size.lock().unwrap() = Some(2);
    *hub.inbox_page_failures.lock().unwrap() = 1;
    let url = start(hub.clone()).await;
    let old_cursor = format!("100:{}", ids[0]);
    let args = [
        "--json",
        "watch",
        "--until",
        "inbox",
        "--after",
        old_cursor.as_str(),
        "--timeout",
        "4",
    ];
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "inbox");
    let returned: Vec<&str> = decision["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        returned,
        ids[1..]
            .iter()
            .rev()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        "a failed later Inbox page must be retried without losing an earlier page"
    );
    assert_eq!(decision["inboxCursor"], format!("600:{}", ids[5]));
    assert_eq!(
        inbox_reads(&hub),
        4,
        "one failed later-page attempt must be retried from the saved cursor"
    );
}

#[tokio::test]
async fn fleet_watch_retries_a_failed_later_page_without_skipping_tasks() {
    let hub = Hub::default();
    let first = "VDEF9MW1430B91M0";
    let later = "B1HVFTVC1MGC2PSK";
    set_fleet_tasks(
        &hub,
        vec![
            fleet_task_summary(first, "running", false, 0, 1),
            fleet_task_summary(later, "idle", true, 1, 1),
        ],
    );
    *hub.fleet_page_size.lock().unwrap() = Some(1);
    *hub.fleet_page_failures.lock().unwrap() = 1;
    let url = start(hub.clone()).await;
    let (out, err) = ok(&["--json", "watch", "--round", "1", "--timeout", "4"], &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{ "id": later, "round": 1 }]));
    assert_eq!(
        task_list_reads(&hub),
        3,
        "one failed later-page attempt must be retried from the saved fleet cursor"
    );
}

#[tokio::test]
async fn any_watch_polls_inbox_while_the_fleet_watermark_is_slow() {
    let hub = Hub::default();
    let old_id = "msg_00000000000000000000000000000009";
    let new_id = "msg_0000000000000000000000000000000a";
    set_inbox_messages(
        &hub,
        vec![
            inbox_message(new_id, 200, "new note"),
            inbox_message(old_id, 100, "old note"),
        ],
    );
    set_fleet_tasks(&hub, Vec::new());
    *hub.stats_delay.lock().unwrap() = Some(Duration::from_secs(5));
    let url = start(hub.clone()).await;
    let old_cursor = format!("100:{old_id}");
    let args = [
        "--json",
        "watch",
        "--until",
        "any",
        "--after",
        old_cursor.as_str(),
        "--timeout",
        "1",
    ];
    let started = Instant::now();
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(
        decision["outcome"], "any",
        "Inbox must still be evaluated while Stats is slow: {decision}"
    );
    assert_eq!(decision["messages"][0]["id"], new_id);
    assert_eq!(decision["inboxCursor"], format!("200:{new_id}"));
    assert!(
        inbox_reads(&hub) >= 1,
        "the Inbox must be polled independently of watermark acquisition"
    );
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "a slow Stats read must not consume the whole deadline before polling Inbox"
    );
}

#[tokio::test]
async fn any_watch_keeps_inbox_pagination_while_stats_retries_back_off() {
    let hub = Hub::default();
    let ids: Vec<String> = (1..=12).map(|n| format!("msg_{n:032x}")).collect();
    let messages: Vec<Value> = ids
        .iter()
        .enumerate()
        .rev()
        .map(|(index, id)| inbox_message(id, 100 * (index as i64 + 1), "note"))
        .collect();
    set_inbox_messages(&hub, messages);
    set_fleet_tasks(&hub, Vec::new());
    *hub.inbox_page_size.lock().unwrap() = Some(1);
    *hub.stats_failures.lock().unwrap() = 100;
    let url = start(hub.clone()).await;
    let old_cursor = format!("100:{}", ids[0]);
    let args = [
        "--json",
        "watch",
        "--until",
        "any",
        "--after",
        old_cursor.as_str(),
        "--timeout",
        "4",
    ];
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "any");
    let returned: Vec<&str> = decision["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        returned,
        ids[1..]
            .iter()
            .rev()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        "the complete Inbox backlog must be returned without cursor gaps"
    );
    assert_eq!(decision["inboxCursor"], format!("1200:{}", ids[11]));
    assert_eq!(inbox_reads(&hub), 12, "each Inbox page is read once");
    assert!(
        stats_reads(&hub) < inbox_reads(&hub),
        "Inbox page progress must not reset the Stats watermark retry schedule: {} Stats reads for {} Inbox reads",
        stats_reads(&hub),
        inbox_reads(&hub)
    );
}

#[tokio::test]
async fn attention_watch_wakes_on_admin_space_chat_mention_and_ignores_peer_chatter() {
    let hub = Hub::default();
    let baseline = "msg_00000000000000000000000000000001";
    let peer = "msg_00000000000000000000000000000002";
    let admin = "msg_00000000000000000000000000000003";
    set_chat_messages(
        &hub,
        vec![chat_message(baseline, "myrlet", 100, &["owner"])],
    );
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        "--until",
        "attention",
        "--space",
        "myrlet",
        "--timeout",
        "8",
    ];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while chat_reads(&hub, "myrlet") == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_chat_messages(
            &hub,
            vec![
                chat_message(peer, "myrlet", 200, &["review-a"]),
                chat_message(baseline, "myrlet", 100, &["owner"]),
            ],
        );
        // A peer Dev/Reviewer handoff in Space Chat must not wake the attention wait.
        tokio::time::sleep(Duration::from_millis(1200)).await;
        set_chat_messages(
            &hub,
            vec![
                chat_message(admin, "myrlet", 300, &["admin"]),
                chat_message(peer, "myrlet", 200, &["review-a"]),
                chat_message(baseline, "myrlet", 100, &["owner"]),
            ],
        );
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["remaining"], json!([]));
    assert_eq!(decision["chatMentions"].as_array().unwrap().len(), 1);
    assert_eq!(decision["chatMentions"][0]["id"], admin);
    assert_eq!(decision["chatMentions"][0]["spaceId"], "myrlet");
    assert_eq!(decision["chatMentions"][0]["mentions"], json!(["admin"]));
}

#[tokio::test]
async fn attention_watch_wakes_on_unread_inbox_message_and_decision_request() {
    let hub = Hub::default();
    let old = "msg_00000000000000000000000000000010";
    let notice = "msg_00000000000000000000000000000011";
    let decision_id = "msg_00000000000000000000000000000012";
    set_inbox_messages(&hub, vec![inbox_message(old, 100, "old note")]);
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        "--until",
        "attention",
        "--space",
        "myrlet",
        "--timeout",
        "5",
    ];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while inbox_reads(&hub) == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut decision_message = inbox_message(decision_id, 300, "choose one");
        decision_message["decision"] = json!({"choices":[{"id":"A","label":"Do A"}]});
        set_inbox_messages(
            &hub,
            vec![
                decision_message,
                inbox_message(notice, 200, "new notice"),
                inbox_message(old, 100, "old note"),
            ],
        );
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    let ids: Vec<&str> = decision["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec![decision_id, notice]);
    assert_eq!(decision["inboxCursor"], format!("300:{decision_id}"));
}

#[tokio::test]
async fn attention_watch_wakes_on_worker_offline_and_new_pending_worker() {
    let hub = Hub::default();
    let existing_pending = worker_entry("0000000000000002", false, "pending");
    set_workers(
        &hub,
        vec![
            worker_entry("0000000000000001", true, "approved"),
            existing_pending.clone(),
        ],
    );
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        "--until",
        "attention",
        "--space",
        "myrlet",
        "--timeout",
        "5",
    ];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while worker_reads(&hub) == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_workers(
            &hub,
            vec![
                worker_entry("0000000000000001", false, "approved"),
                existing_pending,
                worker_entry("0000000000000003", false, "pending"),
            ],
        );
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["workers"],
        json!([
            {"workerId":"0000000000000001","event":"offline"},
            {"workerId":"0000000000000003","event":"pending_approval"}
        ])
    );
}

#[tokio::test]
async fn attention_watch_wakes_only_on_a_newly_failed_task() {
    let hub = Hub::default();
    let already = "ABCDEFGHJKMNPQRS";
    let newly = "ABCDEFGHJKMNPQRT";
    set_status(&hub, already, "failed");
    set_terminal_at_ms(&hub, already, 20);
    let mut already_failed = fleet_task_summary(already, "failed", false, 0, 1);
    // A later ownership change can refresh updatedAtMs on a historical failed Task.
    already_failed["updatedAtMs"] = json!(999);
    set_fleet_tasks(
        &hub,
        vec![
            already_failed.clone(),
            fleet_task_summary(newly, "running", false, 0, 1),
        ],
    );
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        "--until",
        "attention",
        "--space",
        "myrlet",
        "--timeout",
        "5",
    ];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while task_list_reads(&hub) == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_status(&hub, newly, "failed");
        set_terminal_at_ms(&hub, newly, 200);
        let mut newly_failed = fleet_task_summary(newly, "failed", false, 0, 1);
        newly_failed["updatedAtMs"] = json!(200);
        set_fleet_tasks(&hub, vec![already_failed, newly_failed]);
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": newly, "kind": "execution", "status": "failed"}])
    );
}

#[tokio::test]
async fn attention_watch_ignores_routine_task_transitions_and_peer_chatter_until_timeout() {
    let hub = Hub::default();
    let task = "ABCDEFGHJKMNPQRS";
    set_fleet_tasks(&hub, vec![fleet_task_summary(task, "running", false, 0, 1)]);
    set_chat_messages(
        &hub,
        vec![chat_message(
            "msg_00000000000000000000000000000021",
            "myrlet",
            100,
            &[],
        )],
    );
    set_inbox_messages(
        &hub,
        vec![inbox_message(
            "msg_00000000000000000000000000000022",
            100,
            "old",
        )],
    );
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        "--until",
        "attention",
        "--space",
        "myrlet",
        "--timeout",
        "2",
    ];
    let (result, _) = tokio::join!(ok_err(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while task_list_reads(&hub) == 0
                || chat_reads(&hub, "myrlet") == 0
                || inbox_reads(&hub) == 0
                || worker_reads(&hub) == 0
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_fleet_tasks(
            &hub,
            vec![
                fleet_task_summary(task, "idle", true, 1, 1),
                fleet_task_summary("ABCDEFGHJKMNPQRT", "finished", false, 1, 1),
            ],
        );
        let mut read_notice = inbox_message("msg_00000000000000000000000000000023", 200, "read");
        read_notice["readAtMs"] = json!(250);
        set_inbox_messages(
            &hub,
            vec![
                read_notice,
                inbox_message("msg_00000000000000000000000000000022", 100, "old"),
            ],
        );
        set_chat_messages(
            &hub,
            vec![
                chat_message(
                    "msg_00000000000000000000000000000024",
                    "myrlet",
                    200,
                    &["review-a"],
                ),
                chat_message("msg_00000000000000000000000000000021", "myrlet", 100, &[]),
            ],
        );
    });
    let (code, out, err) = result;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["terminal"], json!([]));
    assert_eq!(decision["remaining"], json!([]));
    assert!(decision.get("messages").is_none(), "{decision}");
    assert!(decision.get("chatMentions").is_none(), "{decision}");
    assert!(decision.get("workers").is_none(), "{decision}");
}

#[tokio::test]
async fn attention_watch_wakes_on_owner_mention_without_a_space_filter() {
    let hub = Hub::default();
    let baseline = "msg_00000000000000000000000000000031";
    let owner_mention = "msg_00000000000000000000000000000032";
    set_chat_messages(&hub, vec![chat_message(baseline, "general", 100, &["dev"])]);
    let url = start(hub.clone()).await;
    let args = ["--json", "watch", "--until", "attention", "--timeout", "5"];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while chat_reads(&hub, "general") == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_chat_messages(
            &hub,
            vec![
                chat_message(owner_mention, "general", 200, &["owner"]),
                chat_message(baseline, "general", 100, &["dev"]),
            ],
        );
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["chatMentions"].as_array().unwrap().len(), 1);
    assert!(decision["chatMentions"]
        .as_array()
        .unwrap()
        .iter()
        .all(|mention| mention["id"] != baseline));
    assert_eq!(decision["chatMentions"][0]["id"], owner_mention);
    assert_eq!(decision["chatMentions"][0]["mentions"], json!(["owner"]));
}

#[tokio::test]
async fn attention_watch_preserves_confirmed_chat_mentions_when_a_later_page_fails() {
    let hub = Hub::default();
    let baseline = "msg_00000000000000000000000000000041";
    let peer = "msg_00000000000000000000000000000042";
    let owner_mention = "msg_00000000000000000000000000000043";
    set_chat_messages(&hub, vec![chat_message(baseline, "myrlet", 100, &["dev"])]);
    set_chat_page_size(&hub, 1);
    set_chat_page_failures(&hub, 100);
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        "--until",
        "attention",
        "--space",
        "myrlet",
        "--timeout",
        "5",
    ];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while chat_reads(&hub, "myrlet") == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_chat_messages(
            &hub,
            vec![
                chat_message(owner_mention, "myrlet", 300, &["owner"]),
                chat_message(peer, "myrlet", 200, &["review-a"]),
                chat_message(baseline, "myrlet", 100, &["dev"]),
            ],
        );
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["chatMentions"].as_array().unwrap().len(), 1);
    assert_eq!(decision["chatMentions"][0]["id"], owner_mention);
}

#[tokio::test]
async fn attention_watch_preserves_confirmed_chat_mentions_when_a_later_page_hits_the_deadline() {
    let hub = Hub::default();
    let baseline = "msg_00000000000000000000000000000051";
    let peer = "msg_00000000000000000000000000000052";
    let owner_mention = "msg_00000000000000000000000000000053";
    set_chat_messages(&hub, vec![chat_message(baseline, "myrlet", 100, &["dev"])]);
    set_chat_page_size(&hub, 1);
    set_chat_page_delay(&hub, Duration::from_secs(5));
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        "--until",
        "attention",
        "--space",
        "myrlet",
        "--timeout",
        "2",
    ];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while chat_reads(&hub, "myrlet") == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_chat_messages(
            &hub,
            vec![
                chat_message(owner_mention, "myrlet", 300, &["owner"]),
                chat_message(peer, "myrlet", 200, &["review-a"]),
                chat_message(baseline, "myrlet", 100, &["dev"]),
            ],
        );
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["chatMentions"].as_array().unwrap().len(), 1);
    assert_eq!(decision["chatMentions"][0]["id"], owner_mention);
}

#[tokio::test]
async fn attention_watch_includes_partial_inbox_attention_when_another_source_matches() {
    let hub = Hub::default();
    let old = "msg_00000000000000000000000000000060";
    let notice = "msg_00000000000000000000000000000061";
    let chat_baseline = "msg_00000000000000000000000000000062";
    let owner_mention = "msg_00000000000000000000000000000063";
    set_inbox_messages(&hub, vec![inbox_message(old, 100, "old")]);
    *hub.inbox_page_size.lock().unwrap() = Some(1);
    set_chat_messages(
        &hub,
        vec![chat_message(chat_baseline, "myrlet", 100, &["dev"])],
    );
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        "--until",
        "attention",
        "--space",
        "myrlet",
        "--timeout",
        "5",
    ];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while inbox_reads(&hub) == 0 || chat_reads(&hub, "myrlet") == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut decision = inbox_message(notice, 300, "new notice");
        decision["decision"] = json!({"choices":[{"id":"A","label":"Do A"}]});
        set_inbox_messages(&hub, vec![decision, inbox_message(old, 100, "old")]);
        set_chat_messages(
            &hub,
            vec![
                chat_message(owner_mention, "myrlet", 200, &["owner"]),
                chat_message(chat_baseline, "myrlet", 100, &["dev"]),
            ],
        );
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["messages"][0]["id"], notice);
    assert_eq!(decision["inboxCursor"], format!("100:{old}"));
    assert_eq!(decision["chatMentions"][0]["id"], owner_mention);
}

#[tokio::test]
async fn attention_watch_wakes_on_a_failure_during_the_first_multi_page_task_scan() {
    let hub = Hub::default();
    let running = "ABCDEFGHJKMNPQRS";
    let failing = "ABCDEFGHJKMNPQRT";
    set_fleet_tasks(
        &hub,
        vec![
            fleet_task_summary(running, "running", false, 0, 1),
            fleet_task_summary(failing, "running", false, 0, 1),
        ],
    );
    *hub.fleet_page_size.lock().unwrap() = Some(1);
    *hub.fleet_page_delay.lock().unwrap() = Some(Duration::from_millis(500));
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        "--until",
        "attention",
        "--space",
        "myrlet",
        "--timeout",
        "5",
    ];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(3), async {
            while task_list_reads(&hub) < 2 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        set_status(&hub, failing, "failed");
        set_terminal_at_ms(&hub, failing, 200);
        let mut failed = fleet_task_summary(failing, "failed", false, 0, 1);
        failed["updatedAtMs"] = json!(200);
        set_fleet_tasks(
            &hub,
            vec![fleet_task_summary(running, "running", false, 0, 1), failed],
        );
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": failing, "kind": "execution", "status": "failed"}])
    );
}

#[tokio::test]
async fn attention_watch_wakes_when_a_revoked_worker_repairs_as_pending() {
    let hub = Hub::default();
    let worker_id = "0000000000000004";
    let mut revoked = worker_entry(worker_id, false, "revoked");
    revoked["revoked"] = json!(true);
    set_workers(
        &hub,
        vec![worker_entry("0000000000000001", true, "approved"), revoked],
    );
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        "--until",
        "attention",
        "--space",
        "myrlet",
        "--timeout",
        "5",
    ];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while worker_reads(&hub) == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_workers(
            &hub,
            vec![
                worker_entry("0000000000000001", true, "approved"),
                worker_entry(worker_id, false, "pending"),
            ],
        );
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["workers"],
        json!([{"workerId": worker_id, "event": "pending_approval"}])
    );
}

#[tokio::test]
async fn slow_space_chat_polling_does_not_starve_an_inbox_attention_wake() {
    let hub = Hub::default();
    let old = "msg_00000000000000000000000000000070";
    let decision_id = "msg_00000000000000000000000000000071";
    set_spaces(
        &hub,
        (0..17)
            .map(|index| space_value(&format!("space{index:02}"), "Slow Space"))
            .collect(),
    );
    set_chat_messages(&hub, Vec::new());
    set_chat_delay(&hub, Duration::from_millis(1500));
    set_inbox_messages(&hub, vec![inbox_message(old, 100, "old")]);
    let url = start(hub.clone()).await;
    let args = ["--json", "watch", "--until", "attention", "--timeout", "3"];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while inbox_reads(&hub) == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut decision = inbox_message(decision_id, 300, "choose");
        decision["decision"] = json!({"choices":[{"id":"A","label":"Do A"}]});
        set_inbox_messages(&hub, vec![decision, inbox_message(old, 100, "old")]);
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["messages"][0]["id"], decision_id);
}

#[tokio::test]
async fn slow_space_chat_polling_rotates_fairly_across_rounds() {
    let hub = Hub::default();
    let mention = "msg_00000000000000000000000000000081";
    set_spaces(
        &hub,
        (0..17)
            .map(|index| space_value(&format!("space{index:02}"), "Slow Space"))
            .collect(),
    );
    set_chat_messages(&hub, Vec::new());
    let url = start(hub.clone()).await;
    let args = ["--json", "watch", "--until", "attention", "--timeout", "5"];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while (0..17).any(|index| chat_reads(&hub, &format!("space{index:02}")) == 0) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_chat_delay(&hub, Duration::from_millis(400));
        set_chat_messages(
            &hub,
            vec![chat_message(mention, "space16", 200, &["owner"])],
        );
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["chatMentions"][0]["id"], mention);
    assert_eq!(decision["chatMentions"][0]["spaceId"], "space16");
}

#[tokio::test]
async fn attention_watch_verifies_all_failed_candidates_with_slow_detail_reads() {
    let hub = Hub::default();
    let candidates: Vec<String> = (0..17).map(|index| format!("ATNFA{index:011}")).collect();
    let newest = candidates.last().unwrap().clone();
    let mut summaries = Vec::new();
    for (index, id) in candidates.iter().enumerate() {
        set_status(&hub, id, "failed");
        set_terminal_at_ms(&hub, id, if index == 16 { 200 } else { 20 });
        delay_task_read(&hub, id, Duration::from_millis(400));
        let mut summary = fleet_task_summary(id, "failed", false, 0, 1);
        summary["updatedAtMs"] = json!(if index == 16 { 200 } else { 999 });
        summaries.push(summary);
    }
    set_fleet_tasks(&hub, summaries);
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        "--until",
        "attention",
        "--space",
        "myrlet",
        "--timeout",
        "6",
    ];
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": newest, "kind": "execution", "status": "failed"}])
    );
    assert_eq!(
        task_reads(&hub, &candidates[0]),
        1,
        "confirmed historical failures are cached instead of re-read every cycle"
    );
}

#[tokio::test]
async fn attention_watch_rotates_pending_failed_candidates_after_budget_timeout() {
    let hub = Hub::default();
    let candidates: Vec<String> = (0..9).map(|index| format!("ATPEND{index:010}")).collect();
    let healthy = candidates.last().unwrap().clone();
    let mut summaries = Vec::new();
    for (index, id) in candidates.iter().enumerate() {
        set_status(&hub, id, "failed");
        set_terminal_at_ms(&hub, id, if index == 8 { 200 } else { 20 });
        delay_task_read(&hub, id, Duration::from_millis(600));
        if index < 8 {
            hub.unavailable_tasks.lock().unwrap().insert(id.clone());
        }
        summaries.push(fleet_task_summary(id, "failed", false, 0, 1));
    }
    set_fleet_tasks(&hub, summaries);
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        "--until",
        "attention",
        "--space",
        "myrlet",
        "--timeout",
        "7",
    ];
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": healthy, "kind": "execution", "status": "failed"}])
    );
}

#[tokio::test]
async fn attention_watch_keeps_verifying_pending_failures_when_fleet_pages_retry() {
    let hub = Hub::default();
    let candidates: Vec<String> = (0..9).map(|index| format!("ATPAGE{index:010}")).collect();
    let newest = candidates.last().unwrap().clone();
    let mut tasks = Vec::new();
    for (index, id) in candidates.iter().enumerate() {
        set_status(&hub, id, "failed");
        set_terminal_at_ms(&hub, id, if index == 8 { 200 } else { 20 });
        delay_task_read(&hub, id, Duration::from_millis(600));
        tasks.push(fleet_task_summary(id, "failed", false, 0, 1));
    }
    tasks.push(fleet_task_summary(
        "ATDXYZ0000000000",
        "running",
        false,
        0,
        1,
    ));
    set_fleet_tasks(&hub, tasks);
    *hub.fleet_page_size.lock().unwrap() = Some(9);
    *hub.fleet_page_failures.lock().unwrap() = 100;
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        "--until",
        "attention",
        "--space",
        "myrlet",
        "--timeout",
        "7",
    ];
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": newest, "kind": "execution", "status": "failed"}])
    );
}

#[tokio::test]
async fn global_watch_after_event_replays_from_the_requested_cursor() {
    let hub = Hub::default();
    set_event_frames(
        &hub,
        vec![
            json!({"kind":"task.created","createdAtMs":10,"payload":{"taskId":"A"},"eventSeq":2,"epochId":"epoch-a"}),
            json!({"kind":"task.updated","createdAtMs":11,"payload":{"taskId":"A"},"eventSeq":3,"epochId":"epoch-a"}),
        ],
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &["--json", "watch", "--after-event", "1", "--limit", "1"],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let lines = json_lines(&out);
    assert_eq!(lines.len(), 2, "{out}");
    assert_eq!(lines[0]["type"], "snapshot");
    assert_eq!(lines[1]["type"], "event");
    assert_eq!(lines[1]["event"]["kind"], "task.created");
    assert_eq!(lines[1]["event"]["eventSeq"], 2);
    assert_eq!(lines[1]["event"]["epochId"], "epoch-a");
    let event_paths: Vec<String> = hub
        .all()
        .into_iter()
        .filter(|request| request.path.starts_with("/v1/events"))
        .map(|request| request.path)
        .collect();
    assert_eq!(event_paths, vec!["/v1/events?after_event=1"]);
}

#[tokio::test]
async fn global_watch_reconnect_resumes_from_the_last_event_seq_without_replays() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (out, err) = ok(&["--json", "watch", "--limit", "3"], &url).await;
    assert_eq!(err, "");
    let lines = json_lines(&out);
    assert_eq!(
        lines.iter().map(|line| &line["type"]).collect::<Vec<_>>(),
        ["snapshot", "event", "event", "snapshot", "event"]
    );
    let seqs: Vec<u64> = lines
        .iter()
        .filter(|line| line["type"] == "event")
        .map(|line| line["event"]["eventSeq"].as_u64().unwrap())
        .collect();
    assert_eq!(seqs, vec![1, 2, 3], "no replayed event is delivered twice");
    let event_paths: Vec<String> = hub
        .all()
        .into_iter()
        .filter(|request| request.path.starts_with("/v1/events"))
        .map(|request| request.path)
        .collect();
    assert_eq!(
        event_paths,
        vec!["/v1/events", "/v1/events?after_event=2&epoch=test-epoch"]
    );
}

#[tokio::test]
async fn attention_watch_resumes_after_event_and_wakes_on_a_replayed_failure() {
    let hub = Hub::default();
    let failed = "ABCDEFGHJKMNPQRS";
    set_status(&hub, failed, "failed");
    set_terminal_at_ms(&hub, failed, 50);
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "task.lifecycle",
            "createdAtMs": 50,
            "payload": {"taskId": failed, "kind": "settle", "status": "failed"},
            "eventSeq": 5,
            "epochId": "epoch-resume",
        })],
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "4",
            "--until",
            "attention",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": failed, "kind": "execution", "status": "failed"}])
    );
    assert_eq!(decision["eventSeq"], 5);
    assert_eq!(decision["epochId"], "epoch-resume");
    let event_path = hub
        .all()
        .into_iter()
        .find(|request| request.path.starts_with("/v1/events"))
        .expect("attention resume opens the event stream")
        .path;
    assert_eq!(event_path, "/v1/events?after_event=4");
}

#[tokio::test]
async fn global_watch_epoch_round_trips_and_reports_epoch_mismatch() {
    let hub = Hub::default();
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "resyncRequired",
            "createdAtMs": 70,
            "payload": {
                "resyncRequired": true,
                "reason": "epochMismatch",
                "requestedAfterEvent": 4,
                "requestedEpoch": "epoch-old",
                "currentEventSeq": 90,
            },
            "eventSeq": 90,
            "epochId": "epoch-new",
        })],
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "4",
            "--epoch",
            "epoch-old",
            "--limit",
            "1",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let lines = json_lines(&out);
    assert_eq!(lines.len(), 2, "{out}");
    assert_eq!(lines[1]["type"], "event");
    assert_eq!(lines[1]["event"]["kind"], "resyncRequired");
    assert_eq!(lines[1]["event"]["payload"]["reason"], "epochMismatch");
    assert_eq!(lines[1]["event"]["eventSeq"], 90);
    assert_eq!(lines[1]["event"]["epochId"], "epoch-new");
    let event_path = hub
        .all()
        .into_iter()
        .find(|request| request.path.starts_with("/v1/events"))
        .expect("global watch opens the event stream")
        .path;
    assert_eq!(event_path, "/v1/events?after_event=4&epoch=epoch-old");
}

#[tokio::test]
async fn attention_watch_epoch_mismatch_sets_resync_required_and_new_cursor() {
    let hub = Hub::default();
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "resyncRequired",
            "createdAtMs": 70,
            "payload": {
                "resyncRequired": true,
                "reason": "epochMismatch",
                "requestedAfterEvent": 4,
                "requestedEpoch": "epoch-old",
                "currentEventSeq": 90,
            },
            "eventSeq": 90,
            "epochId": "epoch-new",
        })],
    );
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &[
            "--json",
            "watch",
            "--after-event",
            "4",
            "--epoch",
            "epoch-old",
            "--until",
            "attention",
            "--timeout",
            "1",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["resyncRequired"], true);
    assert_eq!(decision["eventSeq"], 90);
    assert_eq!(decision["epochId"], "epoch-new");
    let event_path = hub
        .all()
        .into_iter()
        .find(|request| request.path.starts_with("/v1/events"))
        .expect("attention resume opens the event stream")
        .path;
    assert_eq!(event_path, "/v1/events?after_event=4&epoch=epoch-old");
}

#[tokio::test]
async fn attention_watch_defaults_to_stream_wake_and_confirms_authoritative_chat() {
    let hub = Hub::default();
    let baseline = "msg_00000000000000000000000000000041";
    let mention = "msg_00000000000000000000000000000042";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_messages(&hub, vec![chat_message(baseline, "myrlet", 100, &[])]);
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "chat.owner_mentioned",
            "createdAtMs": 300,
            "payload": {
                "eventId": "evt_chat",
                "name": "chat.owner_mentioned",
                "timestamp": "1970-01-01T00:00:00Z",
                "data": {
                    "message_id": mention,
                    "space_id": "myrlet",
                    "task_id": null,
                    "mentions": ["owner"]
                },
                "cursor": null
            },
            "eventSeq": 7,
            "epochId": "epoch-stream",
        })],
    );
    set_event_delay(&hub, Duration::from_millis(250));
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        "--until",
        "attention",
        "--space",
        "myrlet",
        "--timeout",
        "3",
    ];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while chat_reads(&hub, "myrlet") == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(80)).await;
        set_chat_messages(
            &hub,
            vec![
                chat_message(mention, "myrlet", 300, &["owner"]),
                chat_message(baseline, "myrlet", 100, &[]),
            ],
        );
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["chatMentions"][0]["id"], mention);
    assert_eq!(decision["eventSeq"], 7);
    assert_eq!(decision["epochId"], "epoch-stream");
    let event_path = hub
        .all()
        .into_iter()
        .find(|request| request.path.starts_with("/v1/events"))
        .expect("attention attaches the event stream by default")
        .path;
    assert_eq!(event_path, "/v1/events");
}

#[tokio::test]
async fn attention_watch_falls_back_to_polling_when_the_event_stream_is_unavailable() {
    let hub = Hub::default();
    let baseline = "msg_00000000000000000000000000000051";
    let mention = "msg_00000000000000000000000000000052";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_messages(&hub, vec![chat_message(baseline, "myrlet", 100, &[])]);
    hub.scripted_server_errors
        .lock()
        .unwrap()
        .insert("GET /v1/events".to_string(), 1);
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        "--until",
        "attention",
        "--space",
        "myrlet",
        "--timeout",
        "3",
    ];
    let (result, _) = tokio::join!(run(&args, Some(&url), Some("admin-token")), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while chat_reads(&hub, "myrlet") == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_chat_messages(
            &hub,
            vec![
                chat_message(mention, "myrlet", 300, &["owner"]),
                chat_message(baseline, "myrlet", 100, &[]),
            ],
        );
    });
    let (code, out, err) = result;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["chatMentions"][0]["id"], mention);
    assert_eq!(decision["resyncRequired"], true);
    assert!(chat_reads(&hub, "myrlet") >= 2);
    assert!(event_requests(&hub) >= 1);
}

#[tokio::test]
async fn attention_watch_keeps_resync_required_from_its_default_event_stream() {
    let hub = Hub::default();
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "resyncRequired",
            "createdAtMs": 70,
            "payload": {
                "resyncRequired": true,
                "reason": "evicted",
                "currentEventSeq": 44,
            },
            "eventSeq": 44,
            "epochId": "epoch-restart",
        })],
    );
    let url = start(hub.clone()).await;
    let (code, out, err) = run(
        &["--json", "watch", "--until", "attention", "--timeout", "1"],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["resyncRequired"], true);
    assert_eq!(decision["eventSeq"], 44);
    assert_eq!(decision["epochId"], "epoch-restart");
}

#[tokio::test]
async fn attention_watch_reports_resync_required_and_continues_polling() {
    let hub = Hub::default();
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "resyncRequired",
            "createdAtMs": 70,
            "payload": {
                "resyncRequired": true,
                "reason": "evicted",
                "requestedAfterEvent": 1,
                "currentEventSeq": 90,
            },
            "eventSeq": 90,
            "epochId": "epoch-new",
        })],
    );
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &[
            "--json",
            "watch",
            "--after-event",
            "1",
            "--until",
            "attention",
            "--timeout",
            "1",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["resyncRequired"], true);
    assert_eq!(decision["eventSeq"], 90);
    assert_eq!(decision["epochId"], "epoch-new");
}

#[tokio::test]
async fn settled_watch_resumes_after_event_and_wakes_on_a_replayed_settlement() {
    let hub = Hub::default();
    let id = "ABCDEFGHJKMNPQRS";
    set_status(&hub, id, "idle");
    hub.task_settled.lock().unwrap().insert(id.to_string(), 1);
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "task.lifecycle",
            "createdAtMs": 900,
            "payload": {"taskId": id, "kind": "settle", "status": "idle"},
            "eventSeq": 8,
            "epochId": "epoch-settled",
        })],
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "7",
            "--until",
            "settled",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{"id": id, "round": 1}]));
    assert_eq!(decision["eventSeq"], 8);
    assert_eq!(decision["epochId"], "epoch-settled");
}

#[tokio::test]
async fn any_watch_resumes_after_event_and_wakes_on_a_replayed_inbox_message() {
    let hub = Hub::default();
    let message_id = "msg_00000000000000000000000000000009";
    set_inbox_messages(&hub, vec![inbox_message(message_id, 300, "new note")]);
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "inbox.changed",
            "createdAtMs": 300,
            "payload": {},
            "eventSeq": 10,
            "epochId": "epoch-any",
        })],
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "9",
            "--until",
            "any",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "any");
    assert_eq!(decision["messages"][0]["id"], message_id);
    assert_eq!(decision["eventSeq"], 10);
    assert_eq!(decision["epochId"], "epoch-any");
}

#[tokio::test]
async fn attention_watch_resumes_after_event_and_wakes_on_a_replayed_chat_mention() {
    let hub = Hub::default();
    let mention_id = "msg_000000000000000000000000000000aa";
    let baseline_id = "msg_000000000000000000000000000000bb";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_messages(
        &hub,
        vec![
            chat_message(mention_id, "myrlet", 200, &["owner"]),
            chat_message(baseline_id, "myrlet", 100, &["dev"]),
        ],
    );
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "inbox.changed",
            "createdAtMs": 200,
            "payload": {},
            "eventSeq": 6,
            "epochId": "epoch-chat",
        })],
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "5",
            "--until",
            "attention",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["chatMentions"][0]["id"], mention_id);
    assert_eq!(decision["eventSeq"], 6);
    assert_eq!(decision["epochId"], "epoch-chat");
}

#[tokio::test]
async fn attention_resume_does_not_skip_a_second_event_during_a_delayed_check() {
    let hub = Hub::default();
    let first = "ABCDEFGHJKMNPQRS";
    let second = "ABCDEFGHJKMNPQRT";
    set_status(&hub, first, "failed");
    set_terminal_at_ms(&hub, first, 50);
    set_status(&hub, second, "failed");
    set_terminal_at_ms(&hub, second, 60);
    delay_task_read(&hub, first, Duration::from_millis(400));
    set_event_frames(
        &hub,
        vec![
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 50,
                "payload": {"taskId": first, "kind": "settle", "status": "failed", "enteredFailed": true},
                "eventSeq": 41,
                "epochId": "epoch-a",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 60,
                "payload": {"taskId": second, "kind": "settle", "status": "failed", "enteredFailed": true},
                "eventSeq": 42,
                "epochId": "epoch-a",
            }),
        ],
    );
    let url = start(hub.clone()).await;

    let (first_out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "40",
            "--until",
            "attention",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let first_decision = parse_decision(&first_out);
    assert_eq!(first_decision["outcome"], "attention");
    assert_eq!(
        first_decision["terminal"],
        json!([{"id": first, "kind": "execution", "status": "failed"}])
    );
    assert_eq!(
        first_decision["eventSeq"], 41,
        "the decision cursor must stop at the confirmed event, not the queued second frame"
    );

    let (second_out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "41",
            "--until",
            "attention",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let second_decision = parse_decision(&second_out);
    assert_eq!(second_decision["outcome"], "attention");
    assert_eq!(
        second_decision["terminal"],
        json!([{"id": second, "kind": "execution", "status": "failed"}])
    );
    assert_eq!(second_decision["eventSeq"], 42);
}

#[tokio::test]
async fn attention_resume_retries_a_transient_task_read_failure() {
    let hub = Hub::default();
    let failed = "ABCDEFGHJKMNPQRS";
    set_status(&hub, failed, "failed");
    set_terminal_at_ms(&hub, failed, 50);
    hub.scripted_retryable_errors
        .lock()
        .unwrap()
        .insert(format!("GET /v1/tasks/{failed}"), 1);
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "task.lifecycle",
            "createdAtMs": 50,
            "payload": {"taskId": failed, "kind": "settle", "status": "failed", "enteredFailed": true},
            "eventSeq": 5,
            "epochId": "epoch-retry",
        })],
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "4",
            "--until",
            "attention",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": failed, "kind": "execution", "status": "failed"}])
    );
    assert_eq!(decision["eventSeq"], 5);
    assert_eq!(
        task_reads(&hub, failed),
        2,
        "a transient 503 retains the candidate and retries"
    );
}

#[tokio::test]
async fn settled_watch_resume_services_events_between_fleet_page_retries() {
    let hub = Hub::default();
    let id = "ABCDEFGHJKMNPQRS";
    set_status(&hub, id, "idle");
    hub.task_settled.lock().unwrap().insert(id.to_string(), 1);
    set_fleet_tasks(
        &hub,
        vec![
            fleet_task_summary(id, "idle", true, 0, 1),
            fleet_task_summary("B1HVFTVC1MGC2PSK", "running", false, 0, 1),
        ],
    );
    *hub.fleet_page_size.lock().unwrap() = Some(1);
    *hub.fleet_page_failures.lock().unwrap() = 100;
    set_event_delay(&hub, Duration::from_millis(200));
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "task.lifecycle",
            "createdAtMs": 900,
            "payload": {"taskId": id, "kind": "settle", "status": "idle"},
            "eventSeq": 5,
            "epochId": "epoch-fleet",
        })],
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "4",
            "--until",
            "settled",
            "--timeout",
            "4",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{"id": id, "round": 1}]));
    assert_eq!(decision["eventSeq"], 5);
    assert!(
        task_list_reads(&hub) >= 2,
        "the fleet scan was retrying a later page"
    );
}

#[tokio::test]
async fn any_watch_resume_enforces_the_inbox_cursor_and_retries_a_failed_page() {
    let hub = Hub::default();
    let old = "msg_00000000000000000000000000000001";
    let boundary = "msg_00000000000000000000000000000002";
    let mid = "msg_00000000000000000000000000000003";
    let newest = "msg_00000000000000000000000000000004";
    set_inbox_messages(
        &hub,
        vec![
            inbox_message(newest, 250, "newest"),
            inbox_message(mid, 200, "mid"),
            inbox_message(boundary, 150, "cursor"),
            inbox_message(old, 100, "old"),
        ],
    );
    *hub.inbox_page_size.lock().unwrap() = Some(1);
    set_inbox_page_failures(&hub, 2);
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "inbox.changed",
            "createdAtMs": 50,
            "payload": {},
            "eventSeq": 8,
            "epochId": "epoch-any",
        })],
    );
    let url = start(hub.clone()).await;
    let cursor = format!("150:{boundary}");

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "7",
            "--after",
            cursor.as_str(),
            "--until",
            "any",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "any");
    let ids: Vec<&str> = decision["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        vec![newest, mid],
        "the explicit cursor excludes itself and older rows: {decision}"
    );
    assert_eq!(
        decision["inboxCursor"],
        format!("250:{newest}"),
        "a complete scan advances to the newest returned message"
    );
}

#[tokio::test]
async fn any_watch_resume_preserves_the_original_cursor_on_a_partial_page_timeout() {
    let hub = Hub::default();
    let boundary = "msg_00000000000000000000000000000012";
    let newer = "msg_00000000000000000000000000000013";
    let older = "msg_00000000000000000000000000000014";
    set_inbox_messages(
        &hub,
        vec![
            inbox_message(newer, 250, "newer"),
            inbox_message(boundary, 150, "cursor"),
            inbox_message(older, 100, "older"),
        ],
    );
    *hub.inbox_page_size.lock().unwrap() = Some(1);
    set_inbox_page_delay(&hub, Duration::from_secs(3));
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "inbox.changed",
            "createdAtMs": 50,
            "payload": {},
            "eventSeq": 8,
            "epochId": "epoch-partial",
        })],
    );
    let url = start(hub.clone()).await;
    let cursor = format!("150:{boundary}");

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "7",
            "--after",
            cursor.as_str(),
            "--until",
            "any",
            "--timeout",
            "1",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "any", "{decision}");
    assert_eq!(decision["messages"][0]["id"], newer);
    assert_eq!(
        decision["inboxCursor"], cursor,
        "an incomplete later page keeps the original cursor so unseen rows are retried"
    );
    assert_eq!(
        decision["eventSeq"], 7,
        "the unfinished resume event stays ahead of the decision cursor"
    );
}

#[tokio::test]
async fn attention_watch_resumes_a_failed_task_once_and_ignores_its_later_finish() {
    let hub = Hub::default();
    let failed = "ABCDEFGHJKMNPQRS";
    set_status(&hub, failed, "failed");
    set_terminal_at_ms(&hub, failed, 50);
    set_event_frames(
        &hub,
        vec![
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 50,
                "payload": {"taskId": failed, "kind": "settle", "status": "failed", "enteredFailed": true},
                "eventSeq": 10,
                "epochId": "epoch-failed",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 70,
                "payload": {"taskId": failed, "kind": "finish", "status": "failed", "enteredFailed": false},
                "eventSeq": 11,
                "epochId": "epoch-failed",
            }),
        ],
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "9",
            "--until",
            "attention",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["eventSeq"], 10);

    let (code, out, err) = run(
        &[
            "--json",
            "watch",
            "--after-event",
            "10",
            "--until",
            "attention",
            "--timeout",
            "1",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(
        decision["eventSeq"], 11,
        "the later Finish is classified and acknowledged without waking attention"
    );
}

#[tokio::test]
async fn settled_watch_timeout_keeps_resync_required_and_the_event_cursor() {
    let hub = Hub::default();
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "resyncRequired",
            "createdAtMs": 70,
            "payload": {
                "resyncRequired": true,
                "reason": "evicted",
                "requestedAfterEvent": 1,
                "currentEventSeq": 90,
            },
            "eventSeq": 90,
            "epochId": "epoch-settled-new",
        })],
    );
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &[
            "--json",
            "watch",
            "--after-event",
            "1",
            "--until",
            "settled",
            "--timeout",
            "1",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["resyncRequired"], true);
    assert_eq!(decision["eventSeq"], 90);
    assert_eq!(decision["epochId"], "epoch-settled-new");
}

#[tokio::test]
async fn settled_watch_resume_retries_a_transient_settlement_read() {
    let hub = Hub::default();
    let id = "ABCDEFGHJKMNPQRS";
    set_status(&hub, id, "idle");
    hub.task_settled.lock().unwrap().insert(id.to_string(), 1);
    hub.scripted_retryable_errors
        .lock()
        .unwrap()
        .insert(format!("GET /v1/tasks/{id}"), 1);
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "task.lifecycle",
            "createdAtMs": 900,
            "payload": {"taskId": id, "kind": "settle", "status": "idle"},
            "eventSeq": 6,
            "epochId": "epoch-settled-retry",
        })],
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "5",
            "--until",
            "settled",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{"id": id, "round": 1}]));
    assert_eq!(decision["eventSeq"], 6);
    assert_eq!(task_reads(&hub, id), 2);
}

#[tokio::test]
async fn attention_resume_retries_a_transient_worker_list_failure() {
    let hub = Hub::default();
    let worker_id = "0000000000000004";
    set_workers(&hub, vec![worker_entry(worker_id, false, "pending")]);
    hub.scripted_retryable_errors
        .lock()
        .unwrap()
        .insert("GET /v1/workers".to_string(), 1);
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "worker.paired",
            "createdAtMs": 50,
            "payload": {"workerId": worker_id, "approval": "pending"},
            "eventSeq": 6,
            "epochId": "epoch-worker",
        })],
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "5",
            "--until",
            "attention",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["workers"],
        json!([{"workerId": worker_id, "event": "pending_approval"}])
    );
    assert_eq!(decision["eventSeq"], 6);
    assert!(
        worker_reads(&hub) >= 2,
        "a transient worker-list failure retains the replayed candidate"
    );
}

#[tokio::test]
async fn attention_resume_returns_confirmed_decision_after_one_bounded_poll_with_a_slow_space() {
    let hub = Hub::default();
    let message_id = "msg_0000000000000000000000000000a001";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_messages(&hub, Vec::new());
    set_chat_delay(&hub, Duration::from_millis(1_500));
    set_inbox_messages(&hub, vec![inbox_message(message_id, 200, "choose")]);
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "inbox.changed",
            "createdAtMs": 200,
            "payload": {},
            "eventSeq": 6,
            "epochId": "epoch-slow",
        })],
    );
    let url = start(hub.clone()).await;

    let (out, err) = tokio::time::timeout(
        Duration::from_secs(4),
        ok(
            &[
                "--json",
                "watch",
                "--after-event",
                "5",
                "--until",
                "attention",
            ],
            &url,
        ),
    )
    .await
    .expect("the confirmed decision must wake without waiting for the slow Space");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["messages"][0]["id"], message_id);
    assert_eq!(
        decision["eventSeq"], 5,
        "the cursor stays before the unfinished Chat scan"
    );
}

#[tokio::test]
async fn attention_resume_checks_a_later_failure_while_a_slow_space_is_unfinished() {
    let hub = Hub::default();
    let message_id = "msg_0000000000000000000000000000a002";
    let failed = "ABCDEFGHJKMNPQRS";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_messages(&hub, Vec::new());
    set_chat_delay(&hub, Duration::from_millis(1_500));
    set_inbox_messages(&hub, vec![inbox_message(message_id, 200, "choose")]);
    set_status(&hub, failed, "failed");
    set_terminal_at_ms(&hub, failed, 300);
    set_event_frames(
        &hub,
        vec![
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 200,
                "payload": {},
                "eventSeq": 6,
                "epochId": "epoch-slow-fail",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 300,
                "payload": {"taskId": failed, "kind": "settle", "status": "failed", "enteredFailed": true},
                "eventSeq": 7,
                "epochId": "epoch-slow-fail",
            }),
        ],
    );
    let url = start(hub.clone()).await;

    let (out, err) = tokio::time::timeout(
        Duration::from_secs(4),
        ok(
            &[
                "--json",
                "watch",
                "--after-event",
                "5",
                "--until",
                "attention",
                "--timeout",
                "5",
            ],
            &url,
        ),
    )
    .await
    .expect("the later failure must be reachable without waiting for the slow Space");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": failed, "kind": "execution", "status": "failed"}])
    );
    assert_eq!(decision["messages"][0]["id"], message_id);
    assert_eq!(
        decision["eventSeq"], 5,
        "the cursor remains before the unfinished Chat work"
    );
}

#[tokio::test]
async fn any_watch_resume_explicit_cursor_scans_messages_older_than_the_first_replayed_hint() {
    let hub = Hub::default();
    let boundary = "msg_00000000000000000000000000000021";
    let older = "msg_00000000000000000000000000000022";
    let newer = "msg_00000000000000000000000000000023";
    set_inbox_messages(
        &hub,
        vec![
            inbox_message(newer, 300, "newest"),
            inbox_message(older, 200, "missed-but-newer-than-cursor"),
            inbox_message(boundary, 100, "cursor"),
        ],
    );
    *hub.inbox_page_size.lock().unwrap() = Some(1);
    set_inbox_page_failures(&hub, 1);
    set_event_delay(&hub, Duration::from_millis(200));
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "inbox.changed",
            "createdAtMs": 300,
            "payload": {},
            "eventSeq": 8,
            "epochId": "epoch-skew",
        })],
    );
    let url = start(hub.clone()).await;
    let cursor = format!("100:{boundary}");

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "7",
            "--after",
            cursor.as_str(),
            "--until",
            "any",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "any");
    let ids: Vec<&str> = decision["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        vec![newer, older],
        "the explicit cursor boundary includes messages newer than it even when older than the event"
    );
    assert_eq!(decision["inboxCursor"], format!("300:{newer}"));
    assert_eq!(
        decision["eventSeq"], 8,
        "the replayed hint that supplied the scan is acknowledged"
    );
    assert_eq!(decision["epochId"], "epoch-skew");
}

#[tokio::test]
async fn any_watch_resume_partial_replay_omits_an_unsafe_baseline_cursor_and_can_be_retried() {
    let hub = Hub::default();
    let newest = "msg_00000000000000000000000000000031";
    let unseen = "msg_00000000000000000000000000000032";
    set_inbox_messages(
        &hub,
        vec![
            inbox_message(newest, 300, "newest"),
            inbox_message(unseen, 200, "unseen"),
        ],
    );
    *hub.inbox_page_size.lock().unwrap() = Some(1);
    set_inbox_page_delay(&hub, Duration::from_secs(3));
    set_event_delay(&hub, Duration::from_millis(200));
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "inbox.changed",
            "createdAtMs": 100,
            "payload": {},
            "eventSeq": 8,
            "epochId": "epoch-partial-replay",
        })],
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "7",
            "--until",
            "any",
            "--timeout",
            "1",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let first = parse_decision(&out);
    assert_eq!(first["outcome"], "any");
    assert_eq!(first["messages"][0]["id"], newest);
    assert!(
        first.get("inboxCursor").is_none(),
        "a partial resume replay must not return the ordinary baseline cursor: {first}"
    );
    assert_eq!(
        first["eventSeq"], 7,
        "the unfinished replay event is not acknowledged"
    );

    set_inbox_page_delay(&hub, Duration::from_millis(0));
    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "7",
            "--until",
            "any",
            "--timeout",
            "4",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let second = parse_decision(&out);
    assert_eq!(second["outcome"], "any");
    let ids: Vec<&str> = second["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert!(
        ids.contains(&unseen),
        "the retry must still see the row hidden behind the partial first scan: {second}"
    );
    assert_eq!(second["inboxCursor"], format!("300:{newest}"));
}

#[tokio::test]
async fn settled_watch_delayed_stats_timeout_reports_a_received_resync_warning() {
    let hub = Hub::default();
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "resyncRequired",
            "createdAtMs": 70,
            "payload": {
                "resyncRequired": true,
                "reason": "evicted",
                "requestedAfterEvent": 1,
                "currentEventSeq": 90,
            },
            "eventSeq": 90,
            "epochId": "epoch-resync-stats",
        })],
    );
    set_stats_delay(&hub, Duration::from_secs(3));
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &[
            "--json",
            "watch",
            "--after-event",
            "1",
            "--until",
            "settled",
            "--timeout",
            "1",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["resyncRequired"], true);
    assert_eq!(decision["eventSeq"], 90);
    assert_eq!(decision["epochId"], "epoch-resync-stats");
}

#[tokio::test]
async fn attention_resume_fast_space_releases_hold_and_next_wait_reaches_second_failure() {
    let hub = Hub::default();
    let first = "ABCDEFGHJKMNPQRS";
    let second = "ABCDEFGHJKMNPQRT";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_messages(&hub, Vec::new());
    set_inbox_messages(&hub, Vec::new());
    set_status(&hub, first, "failed");
    set_terminal_at_ms(&hub, first, 70);
    set_status(&hub, second, "failed");
    set_terminal_at_ms(&hub, second, 80);
    set_event_frames(
        &hub,
        vec![
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 60,
                "payload": {},
                "eventSeq": 6,
                "epochId": "epoch-fast",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 70,
                "payload": {"taskId": first, "kind": "settle", "status": "failed", "enteredFailed": true},
                "eventSeq": 7,
                "epochId": "epoch-fast",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 80,
                "payload": {"taskId": second, "kind": "settle", "status": "failed", "enteredFailed": true},
                "eventSeq": 8,
                "epochId": "epoch-fast",
            }),
        ],
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "5",
            "--until",
            "attention",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": first, "kind": "execution", "status": "failed"}])
    );
    assert_eq!(
        decision["eventSeq"], 7,
        "the fast Chat scan completes and releases the held cursor past A"
    );
    assert_eq!(decision["epochId"], "epoch-fast");

    let cursor = decision["eventSeq"].as_u64().unwrap().to_string();
    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            cursor.as_str(),
            "--until",
            "attention",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": second, "kind": "execution", "status": "failed"}])
    );
    assert_eq!(
        decision["eventSeq"], 8,
        "the next wait resumes from the first decision's actual cursor and reaches B"
    );
}

#[tokio::test]
async fn attention_resume_fast_paginated_chat_reaches_second_page_and_reaches_b_on_next_wait() {
    let hub = Hub::default();
    let first = "ABCDEFGHJKMNPQRS";
    let second = "ABCDEFGHJKMNPQRT";
    let peer_new = "msg_00000000000000000000000000000c01";
    let peer_old = "msg_00000000000000000000000000000c02";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_page_size(&hub, 1);
    set_chat_messages(
        &hub,
        vec![
            chat_message(peer_new, "myrlet", 65, &["dev"]),
            chat_message(peer_old, "myrlet", 55, &["dev"]),
        ],
    );
    set_inbox_messages(&hub, Vec::new());
    set_status(&hub, first, "failed");
    set_terminal_at_ms(&hub, first, 70);
    set_status(&hub, second, "failed");
    set_terminal_at_ms(&hub, second, 80);
    set_event_frames(
        &hub,
        vec![
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 60,
                "payload": {},
                "eventSeq": 6,
                "epochId": "epoch-pages",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 70,
                "payload": {"taskId": first, "kind": "settle", "status": "failed", "enteredFailed": true},
                "eventSeq": 7,
                "epochId": "epoch-pages",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 80,
                "payload": {"taskId": second, "kind": "settle", "status": "failed", "enteredFailed": true},
                "eventSeq": 8,
                "epochId": "epoch-pages",
            }),
        ],
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "5",
            "--until",
            "attention",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": first, "kind": "execution", "status": "failed"}])
    );
    assert_eq!(
        decision["eventSeq"], 7,
        "both fast Chat pages finish before finalizing A"
    );
    assert!(
        chat_reads(&hub, "myrlet") >= 2,
        "the second Chat page must be read before finalizing"
    );

    let cursor = decision["eventSeq"].as_u64().unwrap().to_string();
    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            cursor.as_str(),
            "--until",
            "attention",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": second, "kind": "execution", "status": "failed"}])
    );
    assert_eq!(decision["eventSeq"], 8);
}

#[tokio::test]
async fn attention_resume_fast_paginated_chat_completes_before_a_second_space_mention_reaches_b() {
    let hub = Hub::default();
    let first = "ABCDEFGHJKMNPQRS";
    let second = "ABCDEFGHJKMNPQRT";
    let paginated = "alpha";
    let mentioned = "myrlet";
    let peer_new = "msg_00000000000000000000000000000f01";
    let peer_old = "msg_00000000000000000000000000000f02";
    let mention = "msg_00000000000000000000000000000f03";
    set_spaces(
        &hub,
        vec![
            space_value(paginated, "Alpha"),
            space_value(mentioned, "Myrlet"),
        ],
    );
    set_chat_page_size(&hub, 1);
    set_chat_messages(
        &hub,
        vec![
            chat_message(peer_new, paginated, 65, &["dev"]),
            chat_message(peer_old, paginated, 55, &["dev"]),
            chat_message(mention, mentioned, 60, &["owner"]),
        ],
    );
    set_inbox_messages(&hub, Vec::new());
    set_status(&hub, first, "failed");
    set_terminal_at_ms(&hub, first, 70);
    set_status(&hub, second, "failed");
    set_terminal_at_ms(&hub, second, 80);
    set_event_frames(
        &hub,
        vec![
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 60,
                "payload": {},
                "eventSeq": 6,
                "epochId": "epoch-two-spaces",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 70,
                "payload": {"taskId": first, "kind": "settle", "status": "failed", "enteredFailed": true},
                "eventSeq": 7,
                "epochId": "epoch-two-spaces",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 80,
                "payload": {"taskId": second, "kind": "settle", "status": "failed", "enteredFailed": true},
                "eventSeq": 8,
                "epochId": "epoch-two-spaces",
            }),
        ],
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "5",
            "--until",
            "attention",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": first, "kind": "execution", "status": "failed"}])
    );
    assert_eq!(decision["chatMentions"].as_array().unwrap().len(), 1);
    assert_eq!(decision["chatMentions"][0]["id"], mention);
    assert_eq!(decision["chatMentions"][0]["spaceId"], mentioned);
    assert_eq!(
        decision["eventSeq"], 7,
        "the paginated Space's continuation completes before the mention and A finalize"
    );
    assert!(
        chat_reads(&hub, paginated) >= 2,
        "the second page of the paginated Space must be read"
    );
    assert!(
        hub.all().iter().any(|request| {
            request
                .path
                .starts_with(&format!("/v1/spaces/{paginated}/messages?"))
                && request.path.contains("before=")
        }),
        "the paginated Space must be followed through its before continuation"
    );

    let cursor = decision["eventSeq"].as_u64().unwrap().to_string();
    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            cursor.as_str(),
            "--until",
            "attention",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": second, "kind": "execution", "status": "failed"}])
    );
    assert_eq!(
        decision["eventSeq"], 8,
        "the next wait resumes from the first decision's actual cursor and reaches B"
    );
}

#[tokio::test]
async fn attention_resume_stalled_chat_page_keeps_held_cursor_and_confirmed_mentions() {
    let hub = Hub::default();
    let failed = "ABCDEFGHJKMNPQRS";
    let mention = "msg_00000000000000000000000000000d01";
    let peer = "msg_00000000000000000000000000000d02";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_page_size(&hub, 1);
    set_chat_page_delay(&hub, Duration::from_secs(5));
    set_chat_messages(
        &hub,
        vec![
            chat_message(mention, "myrlet", 65, &["owner"]),
            chat_message(peer, "myrlet", 55, &["dev"]),
        ],
    );
    set_inbox_messages(&hub, Vec::new());
    set_status(&hub, failed, "failed");
    set_terminal_at_ms(&hub, failed, 70);
    set_event_frames(
        &hub,
        vec![
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 60,
                "payload": {},
                "eventSeq": 6,
                "epochId": "epoch-stall-page",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 70,
                "payload": {"taskId": failed, "kind": "settle", "status": "failed", "enteredFailed": true},
                "eventSeq": 7,
                "epochId": "epoch-stall-page",
            }),
        ],
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "5",
            "--until",
            "attention",
            "--timeout",
            "4",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": failed, "kind": "execution", "status": "failed"}])
    );
    assert_eq!(
        decision["chatMentions"][0]["id"], mention,
        "a mention buffered on the completed first page survives a stalled second page"
    );
    assert_eq!(
        decision["eventSeq"], 5,
        "the genuinely stalled Chat scan keeps the held safe cursor"
    );
}

#[tokio::test]
async fn attention_resume_confirmed_match_is_not_lost_to_deadline_with_delayed_stats() {
    let hub = Hub::default();
    let failed = "ABCDEFGHJKMNPQRS";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_messages(&hub, Vec::new());
    set_inbox_messages(&hub, Vec::new());
    set_status(&hub, failed, "failed");
    set_terminal_at_ms(&hub, failed, 70);
    set_stats_delay(&hub, Duration::from_millis(200));
    set_event_frames(
        &hub,
        vec![
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 60,
                "payload": {},
                "eventSeq": 6,
                "epochId": "epoch-deadline",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 70,
                "payload": {"taskId": failed, "kind": "settle", "status": "failed", "enteredFailed": true},
                "eventSeq": 7,
                "epochId": "epoch-deadline",
            }),
        ],
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "5",
            "--until",
            "attention",
            "--timeout",
            "1",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": failed, "kind": "execution", "status": "failed"}])
    );
    assert_eq!(
        decision["eventSeq"], 7,
        "the fast post-arm poll completes and releases the held cursor"
    );
}

#[tokio::test]
async fn attention_resume_confirmed_match_wins_deadline_with_slow_chat_and_delayed_stats() {
    let hub = Hub::default();
    let failed = "ABCDEFGHJKMNPQRS";
    let mention = "msg_00000000000000000000000000000e01";
    let peer = "msg_00000000000000000000000000000e02";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_page_size(&hub, 1);
    set_chat_page_delay(&hub, Duration::from_secs(2));
    set_chat_messages(
        &hub,
        vec![
            chat_message(mention, "myrlet", 65, &["owner"]),
            chat_message(peer, "myrlet", 55, &["dev"]),
        ],
    );
    set_inbox_messages(&hub, Vec::new());
    set_status(&hub, failed, "failed");
    set_terminal_at_ms(&hub, failed, 70);
    set_stats_delay(&hub, Duration::from_millis(200));
    set_event_frames(
        &hub,
        vec![
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 60,
                "payload": {},
                "eventSeq": 6,
                "epochId": "epoch-deadline-slow",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 70,
                "payload": {"taskId": failed, "kind": "settle", "status": "failed", "enteredFailed": true},
                "eventSeq": 7,
                "epochId": "epoch-deadline-slow",
            }),
        ],
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "5",
            "--until",
            "attention",
            "--timeout",
            "1",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": failed, "kind": "execution", "status": "failed"}])
    );
    assert_eq!(
        decision["chatMentions"][0]["id"], mention,
        "confirmed mentions from the completed first page are retained at the deadline"
    );
    assert_eq!(
        decision["eventSeq"], 5,
        "an unfinished Chat scan at the deadline returns attention with the held cursor"
    );
}

#[tokio::test]
async fn attention_resume_bounds_a_paginated_inbox_burst_and_keeps_signal_order() {
    let hub = Hub::default();
    let failed = "ABCDEFGHJKMNPQRS";
    let ids: Vec<String> = (1..=5)
        .map(|index| format!("msg_0000000000000000000000000000b00{index}"))
        .collect();
    let old = "msg_0000000000000000000000000000b000";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_messages(&hub, Vec::new());
    let mut messages = Vec::new();
    for (index, id) in ids.iter().enumerate().rev() {
        messages.push(inbox_message(id, 100 * (index as i64 + 1), "attention"));
    }
    messages.push(inbox_message(old, 50, "older"));
    set_inbox_messages(&hub, messages);
    *hub.inbox_page_size.lock().unwrap() = Some(1);
    set_status(&hub, failed, "failed");
    set_terminal_at_ms(&hub, failed, 550);
    set_event_frames(
        &hub,
        vec![
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 100,
                "payload": {},
                "eventSeq": 6,
                "epochId": "epoch-burst",
            }),
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 200,
                "payload": {},
                "eventSeq": 7,
                "epochId": "epoch-burst",
            }),
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 300,
                "payload": {},
                "eventSeq": 8,
                "epochId": "epoch-burst",
            }),
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 400,
                "payload": {},
                "eventSeq": 9,
                "epochId": "epoch-burst",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 550,
                "payload": {
                    "taskId": failed,
                    "kind": "settle",
                    "status": "failed",
                    "enteredFailed": true,
                },
                "eventSeq": 10,
                "epochId": "epoch-burst",
            }),
        ],
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "5",
            "--until",
            "attention",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    let matched: Vec<&str> = decision["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        matched,
        ids.iter().rev().map(String::as_str).collect::<Vec<_>>(),
        "the newest-first Inbox view is preserved without duplicates"
    );
    assert_eq!(
        decision["terminal"],
        json!([{"id": failed, "kind": "execution", "status": "failed"}])
    );
    assert_eq!(
        decision["eventSeq"], 10,
        "covered inbox changes and the later failure advance in sequence"
    );
    assert_eq!(decision["epochId"], "epoch-burst");
    assert!(
        inbox_reads(&hub) <= 9,
        "the burst must reuse one paginated scan instead of rereading for every change: {}",
        inbox_reads(&hub)
    );
}

#[tokio::test]
async fn resumed_watch_surfaces_a_permanent_stream_failure_and_keeps_polling() {
    let hub = Hub::default();
    hub.scripted_server_errors
        .lock()
        .unwrap()
        .insert("GET /v1/events".to_string(), 1);
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &[
            "--json",
            "watch",
            "--after-event",
            "7",
            "--until",
            "attention",
            "--timeout",
            "1",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(
        err.trim(),
        "warning: event resume stream is unavailable (HTTP 500); continuing authoritative polling and full reconciliation is required"
    );
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["resyncRequired"], true);
    assert_eq!(decision["eventSeq"], 7);
    assert!(
        stats_reads(&hub) >= 1 && inbox_reads(&hub) >= 1,
        "authoritative polling continues after the permanent stream failure"
    );
}

#[tokio::test]
async fn resumed_attention_and_settled_checks_ignore_archived_tasks() {
    let hub = Hub::default();
    let failed = "ABCDEFGHJKMNPQRS";
    let settled = "ABCDEFGHJKMNPQRT";
    set_status(&hub, failed, "failed");
    set_terminal_at_ms(&hub, failed, 50);
    set_archived_at_ms(&hub, failed, 100);
    set_status(&hub, settled, "idle");
    hub.task_settled
        .lock()
        .unwrap()
        .insert(settled.to_string(), 1);
    set_archived_at_ms(&hub, settled, 200);
    let url = start(hub.clone()).await;

    set_event_frames(
        &hub,
        vec![json!({
            "kind": "task.lifecycle",
            "createdAtMs": 50,
            "payload": {
                "taskId": failed,
                "kind": "settle",
                "status": "failed",
                "enteredFailed": true,
            },
            "eventSeq": 5,
            "epochId": "epoch-archived",
        })],
    );
    let (code, out, err) = run(
        &[
            "--json",
            "watch",
            "--after-event",
            "4",
            "--until",
            "attention",
            "--timeout",
            "1",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["terminal"], json!([]));
    assert_eq!(decision["eventSeq"], 5);
    assert!(task_reads(&hub, failed) >= 1);

    set_event_frames(
        &hub,
        vec![json!({
            "kind": "task.lifecycle",
            "createdAtMs": 900,
            "payload": {"taskId": settled, "kind": "settle", "status": "idle"},
            "eventSeq": 6,
            "epochId": "epoch-archived",
        })],
    );
    let (code, out, err) = run(
        &[
            "--json",
            "watch",
            "--after-event",
            "5",
            "--until",
            "settled",
            "--timeout",
            "1",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["terminal"], json!([]));
    assert_eq!(decision["eventSeq"], 6);
    assert!(task_reads(&hub, settled) >= 1);

    set_event_frames(
        &hub,
        vec![json!({
            "kind": "task.lifecycle",
            "createdAtMs": 900,
            "payload": {"taskId": settled, "kind": "settle", "status": "idle"},
            "eventSeq": 7,
            "epochId": "epoch-archived",
        })],
    );
    let (code, out, err) = run(
        &[
            "--json",
            "watch",
            "--after-event",
            "6",
            "--until",
            "any",
            "--timeout",
            "1",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["terminal"], json!([]));
    assert_eq!(decision["eventSeq"], 7);
    assert!(task_reads(&hub, settled) >= 2);
}

#[tokio::test]
async fn settled_resume_coalesces_consecutive_settlements_and_stops_before_unresolved() {
    let hub = Hub::default();
    let first = "ABCDEFGHJKMNPQRS";
    let second = "ABCDEFGHJKMNPQRT";
    let blocked = "ABCDEFGHJKMNPQRV";
    for id in [first, second, blocked] {
        set_status(&hub, id, "idle");
        hub.task_settled.lock().unwrap().insert(id.to_string(), 1);
    }
    hub.scripted_retryable_errors
        .lock()
        .unwrap()
        .insert(format!("GET /v1/tasks/{blocked}"), 1);
    set_event_frames(
        &hub,
        vec![
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 100,
                "payload": {"taskId": first, "kind": "settle", "status": "idle"},
                "eventSeq": 6,
                "epochId": "epoch-coalesce",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 200,
                "payload": {"taskId": first, "kind": "settle", "status": "idle"},
                "eventSeq": 7,
                "epochId": "epoch-coalesce",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 300,
                "payload": {"taskId": second, "kind": "settle", "status": "idle"},
                "eventSeq": 8,
                "epochId": "epoch-coalesce",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 400,
                "payload": {"taskId": blocked, "kind": "settle", "status": "idle"},
                "eventSeq": 9,
                "epochId": "epoch-coalesce",
            }),
        ],
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "5",
            "--until",
            "settled",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "round");
    assert_eq!(
        decision["terminal"],
        json!([
            {"id": first, "round": 1},
            {"id": second, "round": 1}
        ]),
        "consecutive settlements are coalesced in order and the repeated Round is deduplicated"
    );
    assert_eq!(
        decision["eventSeq"], 8,
        "the unresolved settlement stays at the front for the next wait"
    );
    assert_eq!(decision["epochId"], "epoch-coalesce");

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "8",
            "--until",
            "settled",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{"id": blocked, "round": 1}]));
    assert_eq!(decision["eventSeq"], 9);
}

#[tokio::test]
async fn any_resume_coalesces_settlements_and_stops_before_an_intervening_inbox_change() {
    let hub = Hub::default();
    let first = "ABCDEFGHJKMNPQRS";
    let second = "ABCDEFGHJKMNPQRT";
    let message = "msg_0000000000000000000000000000c001";
    for id in [first, second] {
        set_status(&hub, id, "idle");
        hub.task_settled.lock().unwrap().insert(id.to_string(), 1);
    }
    set_inbox_messages(&hub, vec![inbox_message(message, 500, "new note")]);
    set_event_frames(
        &hub,
        vec![
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 100,
                "payload": {"taskId": first, "kind": "settle", "status": "idle"},
                "eventSeq": 6,
                "epochId": "epoch-any-coalesce",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 200,
                "payload": {"taskId": first, "kind": "settle", "status": "idle"},
                "eventSeq": 7,
                "epochId": "epoch-any-coalesce",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 300,
                "payload": {"taskId": second, "kind": "settle", "status": "idle"},
                "eventSeq": 8,
                "epochId": "epoch-any-coalesce",
            }),
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 500,
                "payload": {},
                "eventSeq": 9,
                "epochId": "epoch-any-coalesce",
            }),
        ],
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "5",
            "--until",
            "any",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "any");
    assert_eq!(
        decision["terminal"],
        json!([
            {"id": first, "round": 1},
            {"id": second, "round": 1}
        ])
    );
    assert!(
        decision.get("messages").is_none(),
        "the intervening Inbox change is preserved for the next wait: {decision}"
    );
    assert_eq!(decision["eventSeq"], 8);
    assert_eq!(decision["epochId"], "epoch-any-coalesce");

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "8",
            "--until",
            "any",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "any");
    assert_eq!(decision["messages"][0]["id"], message);
    assert_eq!(decision["eventSeq"], 9);
}
