//! Targeted watch decisions, deadlines, fatal errors, and usage validation.

use std::time::{Duration, Instant};

use super::*;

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
        json!([{ "id": "VDEF9MW1430B91M0", "status": "finished" }])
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
        wait_while(|| task_reads(&hub, id) == 0).await;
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
        wait_while(|| task_reads(&hub, offline) == 0).await;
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
        json!([{ "id": "VDEF9MW1430B91M0", "status": "finished" }])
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
        vec!["watch", "--after-event", "1", "--epoch", "   "],
        vec!["watch", "--after-event", "1", "--epoch", "a\nb"],
        vec!["watch", "--after-event", "1", "--epoch", &"x".repeat(129)],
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
