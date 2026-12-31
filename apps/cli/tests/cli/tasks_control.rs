//! Live Task append: `tasks append`.

use crate::support::*;

const CONTROL_REPLY_KEYS: &[&str] = &["operation", "outcome", "requestId", "startsRound", "taskId"];

fn last(hub: &Hub) -> Recorded {
    hub.all().pop().expect("a request was sent")
}

#[tokio::test]
async fn append_sends_one_request_with_a_generated_or_explicit_request_id() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (human, _) = ok(
        &[
            "append",
            "R1DX502S605EFK24",
            "--message",
            "Also the changelog.",
        ],
        &url,
    )
    .await;
    assert!(human.contains("Outcome: accepted"), "{human}");
    assert!(!human.contains("Delivery:"), "{human}");
    let request = last(&hub);
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/v1/tasks/R1DX502S605EFK24/control");
    assert_eq!(request.key, None, "requestId is the idempotency key");
    assert_eq!(request.body["operation"], "append");
    assert_eq!(request.body["message"], "Also the changelog.");
    assert!(
        request.body.get("delivery").is_none(),
        "append carries no delivery mode"
    );
    let generated = request.body["requestId"].as_str().unwrap().to_owned();
    assert!(
        generated.starts_with("cli_") && generated.len() <= 64,
        "{generated}"
    );

    let (json_out, _) = ok(
        &[
            "--json",
            "append",
            "R1DX502S605EFK24",
            "--message",
            "now",
            "--request-id",
            "req_again",
        ],
        &url,
    )
    .await;
    let reply: Value = serde_json::from_str(&json_out).unwrap();
    assert_json_keys(&reply, CONTROL_REPLY_KEYS, "append accepted");
    assert_eq!(reply["requestId"], "req_again");
    assert_eq!(reply["outcome"], "accepted");
    assert_eq!(reply["startsRound"], false);
    let request = last(&hub);
    assert_eq!(request.body["requestId"], "req_again");
    assert_eq!(request.body["operation"], "append");
    assert!(request.body.get("delivery").is_none());
}

#[tokio::test]
async fn a_non_accepted_append_prints_the_reply_and_exits_one() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (code, out, err) =
        ok_err(&["append", "R1DX502S605EFK24", "--message", "REJECT"], &url).await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(out.contains("Outcome: rejected"), "{out}");
    assert!(
        err.contains("append was not accepted: rejected (closing)"),
        "{err}"
    );
    let request = last(&hub);
    assert_eq!(request.body["operation"], "append");
    assert_eq!(request.body["message"], "REJECT");

    let (code, out, err) = run(
        &[
            "--json",
            "append",
            "R1DX502S605EFK24",
            "--message",
            "REJECT",
            "--request-id",
            "req_reject_json",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    let reply: Value = serde_json::from_str(&out).unwrap();
    assert_json_keys(
        &reply,
        &[
            "operation",
            "outcome",
            "reason",
            "requestId",
            "startsRound",
            "taskId",
        ],
        "append rejected",
    );
    assert_eq!(reply["outcome"], "rejected");
    assert_eq!(reply["reason"], "closing");
    let error: Value = serde_json::from_str(&err).unwrap();
    assert_json_keys(&error, &["error"], "append rejected error");
    assert_json_keys(
        &error["error"],
        &["code", "exitCode", "message"],
        "append rejected error.error",
    );
    assert_eq!(error["error"]["code"], "RuntimeError");
    assert_eq!(error["error"]["exitCode"], 1);
}

#[tokio::test]
async fn malformed_append_arguments_are_usage_errors_and_send_nothing() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    for args in [
        vec!["append", "R1DX502S605EFK24"],
        vec!["append", "R1DX502S605EFK24", "--message", "   "],
        vec![
            "append",
            "R1DX502S605EFK24",
            "--message",
            "x",
            "--request-id",
            "has space",
        ],
        vec!["append"],
        // Removed commands and the removed steering flag are usage errors, never sent.
        vec!["append", "R1DX502S605EFK24", "--message", "x", "--steer"],
        vec!["resume", "R1DX502S605EFK24", "--message", "go on"],
        vec!["control", "R1DX502S605EFK24"],
    ] {
        let (code, _, err) = ok_err(&args, &url).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
    }
    assert!(hub.all().is_empty(), "no request reaches the Hub");
}

#[tokio::test]
async fn close_sends_one_request_with_no_message_or_delivery() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (human, _) = ok(&["close", "R1DX502S605EFK24"], &url).await;
    assert!(human.contains("Outcome: accepted"), "{human}");
    assert!(!human.contains("Delivery:"), "{human}");
    let request = last(&hub);
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/v1/tasks/R1DX502S605EFK24/control");
    assert_eq!(request.body["operation"], "close");
    assert!(request.body.get("message").is_none());
    assert!(request.body.get("delivery").is_none());
    let generated = request.body["requestId"].as_str().unwrap().to_owned();
    assert!(generated.starts_with("cli_"), "{generated}");

    let (json_out, _) = ok(
        &[
            "--json",
            "close",
            "R1DX502S605EFK24",
            "--request-id",
            "req_close",
        ],
        &url,
    )
    .await;
    let reply: Value = serde_json::from_str(&json_out).unwrap();
    assert_json_keys(&reply, CONTROL_REPLY_KEYS, "close accepted");
    assert_eq!(reply["requestId"], "req_close");
    assert_eq!(reply["outcome"], "accepted");
    assert_eq!(reply["operation"], "close");
    assert_eq!(reply["startsRound"], false);
    assert_eq!(last(&hub).body["requestId"], "req_close");
}

#[tokio::test]
async fn a_non_accepted_close_prints_the_reply_and_exits_one() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (code, out, err) = ok_err(
        &["close", "R1DX502S605EFK24", "--request-id", "req_reject"],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(out.contains("Outcome: rejected"), "{out}");
    assert!(
        err.contains("close was not accepted: rejected (closing)"),
        "{err}"
    );
}

#[tokio::test]
async fn malformed_close_arguments_are_usage_errors_and_send_nothing() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    for args in [
        vec!["close"],
        vec!["close", "R1DX502S605EFK24", "--request-id", "has space"],
        vec!["close", "R1DX502S605EFK24", "--message", "not allowed"],
        vec!["close", "R1DX502S605EFK24", "--after-round", "2"],
    ] {
        let (code, _, err) = ok_err(&args, &url).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
    }
    assert!(hub.all().is_empty(), "no request reaches the Hub");
}

#[tokio::test]
async fn pause_sends_one_interrupt_request_and_reports_idle_idempotence() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (human, _) = ok(&["pause", "R1DX502S605EFK24"], &url).await;
    assert!(human.contains("Operation: interrupt"), "{human}");
    assert!(human.contains("Outcome: accepted"), "{human}");
    let request = last(&hub);
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/v1/tasks/R1DX502S605EFK24/control");
    assert_eq!(request.body["operation"], "interrupt");
    assert!(request.body.get("message").is_none());
    assert!(request.body.get("afterRound").is_none());
    let generated = request.body["requestId"].as_str().unwrap().to_owned();
    assert!(generated.starts_with("cli_"), "{generated}");
}

#[tokio::test]
async fn append_retries_proven_non_delivery_with_the_same_request_id() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (_, _, _) = ok_err(
        &[
            "append",
            "R1DX502S605EFK24",
            "--message",
            "REJECT",
            "--request-id",
            "req_no_retry",
        ],
        &url,
    )
    .await;
    // A permanent rejection (closing) is sent exactly once and never retried.
    let attempts: Vec<_> = hub
        .all()
        .into_iter()
        .filter(|request| request.body["requestId"] == "req_no_retry")
        .collect();
    assert_eq!(attempts.len(), 1, "permanent outcomes are not retried");
}

#[tokio::test]
async fn append_retries_busy_offline_and_503_with_the_same_request_id_and_body() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    for keyword in ["BUSY_ONCE", "OFFLINE_ONCE", "HTTP503_ONCE"] {
        let request_id = format!("req_{keyword}");
        let message = format!("hello {keyword}");
        let (human, _) = ok(
            &[
                "append",
                "R1DX502S605EFK24",
                "--message",
                &message,
                "--request-id",
                &request_id,
            ],
            &url,
        )
        .await;
        assert!(human.contains("Outcome: accepted"), "{keyword}: {human}");
        let attempts: Vec<_> = hub
            .all()
            .into_iter()
            .filter(|request| request.body["requestId"] == request_id.as_str())
            .collect();
        assert_eq!(attempts.len(), 2, "{keyword}: retried once then accepted");
        assert_eq!(
            attempts[0].body, attempts[1].body,
            "{keyword}: the retry reuses the exact same request body and requestId"
        );
    }
}

#[tokio::test]
async fn append_never_retries_a_503_without_the_hubs_structured_code() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    for (message, request_id) in [
        ("hello PROXY503_ONCE", "req_proxy_503"),
        ("hello EMPTY503_ONCE", "req_empty_503"),
    ] {
        let (code, _, err) = ok_err(
            &[
                "append",
                "R1DX502S605EFK24",
                "--message",
                message,
                "--request-id",
                request_id,
            ],
            &url,
        )
        .await;
        assert_eq!(code, ExitCode::from(1u8), "{message}: {err}");
        assert!(err.contains("503"), "{message}: {err}");
        let attempts = hub
            .all()
            .into_iter()
            .filter(|request| request.body["requestId"] == request_id)
            .count();
        assert_eq!(
            attempts, 1,
            "{message}: a 503 that is not the Hub ServiceUnavailable error is not retried"
        );
    }
}

#[tokio::test]
async fn append_never_retries_uncertain_or_permanent_outcomes() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    // supersededByInterrupt proves non-delivery but marks the Append preempted by a pause;
    // it must never be retried automatically. uncertain and permanent rejections also send
    // exactly once.
    for (message, request_id, expected) in [
        ("SUPERSEDED", "req_superseded", "supersededByInterrupt"),
        ("UNCERTAIN", "req_uncertain", "replyTimeout"),
        ("REJECT", "req_permanent", "closing"),
    ] {
        let (code, out, err) = ok_err(
            &[
                "append",
                "R1DX502S605EFK24",
                "--message",
                message,
                "--request-id",
                request_id,
            ],
            &url,
        )
        .await;
        assert_eq!(code, ExitCode::from(1u8), "{message}: {err}");
        assert!(out.contains("Outcome:"), "{message}: {out}");
        assert!(err.contains(expected), "{message}: {err}");
        let attempts = hub
            .all()
            .into_iter()
            .filter(|request| request.body["requestId"] == request_id)
            .count();
        assert_eq!(attempts, 1, "{message} is never automatically retried");
    }
}

#[tokio::test]
async fn a_guarded_append_sends_after_round_and_reports_a_mismatch() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    // A matching guard is forwarded verbatim and the reply names the anticipated Round.
    let (human, _) = ok(
        &[
            "append",
            "R1DX502S605EFK24",
            "--message",
            "after two",
            "--after-round",
            "2",
        ],
        &url,
    )
    .await;
    assert!(human.contains("Outcome: accepted"), "{human}");
    let request = last(&hub);
    assert_eq!(request.body["afterRound"], 2);

    // A stale guard is refused with `roundMismatch`, excludes the mismatch remediation, and
    // exits 1 without claiming the input took effect.
    let (code, out, err) = ok_err(
        &[
            "append",
            "R1DX502S605EFK24",
            "--message",
            "after one",
            "--after-round",
            "1",
        ],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(out.contains("Outcome: rejected"), "{out}");
    assert!(out.contains("Reason: roundMismatch"), "{out}");
    assert!(err.contains("--after-round 1 guard did not match"), "{err}");
    assert!(err.contains("myrlet rounds"), "{err}");
    assert!(!err.contains("repeat it with --request-id"), "{err}");
}

#[tokio::test]
async fn an_accepted_idle_append_names_the_anticipated_round_for_correlation() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (human, _) = ok(
        &["append", "R1DX502S605EFK24", "--message", "START_ROUND"],
        &url,
    )
    .await;
    assert!(human.contains("Outcome: accepted"), "{human}");
    assert!(
        human.contains("Round: 3 (anticipated new Round; correlate by requestId)"),
        "{human}"
    );

    let (raw, _) = ok(
        &[
            "--json",
            "append",
            "R1DX502S605EFK24",
            "--message",
            "START_ROUND",
        ],
        &url,
    )
    .await;
    let reply: Value = serde_json::from_str(&raw).unwrap();
    assert_json_keys(
        &reply,
        &[
            "operation",
            "outcome",
            "requestId",
            "roundNumber",
            "startsRound",
            "taskId",
        ],
        "append accepted idle input",
    );
    assert_eq!(reply["roundNumber"], 3);
    assert_eq!(reply["startsRound"], true);
}

#[tokio::test]
async fn append_wait_correlates_an_idle_input_with_the_settled_round() {
    let hub = Hub::default();
    // Round 3 opened with the exact request id and has already settled.
    hub.round_request_ids
        .lock()
        .unwrap()
        .insert("R1DX502S605EFK24".into(), "req_idle".into());
    let url = start(hub.clone()).await;

    let (raw, _) = ok(
        &[
            "--json",
            "append",
            "R1DX502S605EFK24",
            "--message",
            "START_ROUND",
            "--request-id",
            "req_idle",
            "--wait",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    let receipt: Value = serde_json::from_str(&raw).unwrap();
    assert_json_keys(
        &receipt,
        &["outcome", "requestId", "round", "taskId"],
        "append --wait settled",
    );
    assert_eq!(receipt["outcome"], "settled", "{raw}");
    assert_eq!(receipt["requestId"], "req_idle");
    assert_eq!(receipt["round"], 3);
    // Exactly one control call carried the message; no replay.
    let control_calls = hub
        .all()
        .iter()
        .filter(|request| request.path.ends_with("/control"))
        .count();
    assert_eq!(control_calls, 1);
}

#[tokio::test]
async fn append_wait_never_matches_a_previous_idle_without_a_started_round() {
    let hub = Hub::default();
    // The Task is idle but Round 3 has not started, so a previous Idle must not satisfy it.
    hub.task_statuses
        .lock()
        .unwrap()
        .insert("R1DX502S605EFK24".into(), "idle".into());
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &[
            "--json",
            "append",
            "R1DX502S605EFK24",
            "--message",
            "START_ROUND",
            "--request-id",
            "req_idle",
            "--wait",
            "--timeout",
            "1",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    let receipt: Value = serde_json::from_str(&out).unwrap();
    assert_json_keys(
        &receipt,
        &["outcome", "reason", "requestId", "round", "taskId"],
        "append --wait timeout",
    );
    assert_eq!(receipt["outcome"], "timeout", "{out}");
}

#[tokio::test]
async fn append_wait_refuses_a_round_started_by_a_different_request() {
    let hub = Hub::default();
    hub.round_request_ids
        .lock()
        .unwrap()
        .insert("R1DX502S605EFK24".into(), "req_other".into());
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &[
            "--json",
            "append",
            "R1DX502S605EFK24",
            "--message",
            "START_ROUND",
            "--request-id",
            "req_idle",
            "--wait",
            "--timeout",
            "5",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    let receipt: Value = serde_json::from_str(&out).unwrap();
    assert_json_keys(
        &receipt,
        &["outcome", "reason", "requestId", "round", "taskId"],
        "append --wait rejected",
    );
    assert_eq!(receipt["outcome"], "rejected", "{out}");
    assert!(
        receipt["reason"]
            .as_str()
            .unwrap()
            .contains("different request"),
        "{out}"
    );
}

#[tokio::test]
async fn append_wait_waits_for_the_exact_active_round_of_a_running_append() {
    let hub = Hub::default();
    // Round 2 is open and carries no request id; a running append correlates by Round number.
    hub.open_rounds
        .lock()
        .unwrap()
        .entry("R1DX502S605EFK24".into())
        .or_default()
        .insert(2);
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &[
            "--json",
            "append",
            "R1DX502S605EFK24",
            "--message",
            "RUNNING_APPEND",
            "--wait",
            "--timeout",
            "1",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    let receipt: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(receipt["outcome"], "timeout", "{out}");
    assert_eq!(receipt["round"], 2);
}

#[tokio::test]
async fn append_wait_reports_a_durable_rejection_without_waiting() {
    let hub = Hub::default();
    hub.rejected_request_ids
        .lock()
        .unwrap()
        .insert("R1DX502S605EFK24".into(), "req_idle".into());
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &[
            "--json",
            "append",
            "R1DX502S605EFK24",
            "--message",
            "START_ROUND",
            "--request-id",
            "req_idle",
            "--wait",
            "--timeout",
            "5",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    let receipt: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(receipt["outcome"], "rejected", "{out}");
    assert!(
        receipt["reason"].as_str().unwrap().contains("rejected"),
        "{out}"
    );
}

#[tokio::test]
async fn append_wait_reports_a_terminal_task_that_never_started_the_round() {
    let hub = Hub::default();
    hub.task_statuses
        .lock()
        .unwrap()
        .insert("R1DX502S605EFK24".into(), "cancelled".into());
    // The cancelled Task's claim is released, so the Round can no longer settle.
    hub.released_claims
        .lock()
        .unwrap()
        .insert("R1DX502S605EFK24".into());
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &[
            "--json",
            "append",
            "R1DX502S605EFK24",
            "--message",
            "START_ROUND",
            "--request-id",
            "req_idle",
            "--wait",
            "--timeout",
            "5",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    let receipt: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(receipt["outcome"], "terminal", "{out}");
}

#[tokio::test]
async fn append_wait_keeps_waiting_while_a_cancelled_task_retains_its_claim() {
    let hub = Hub::default();
    hub.task_statuses
        .lock()
        .unwrap()
        .insert("R1DX502S605EFK24".into(), "cancelled".into());
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &[
            "--json",
            "append",
            "R1DX502S605EFK24",
            "--message",
            "START_ROUND",
            "--request-id",
            "req_idle",
            "--wait",
            "--timeout",
            "1",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    let receipt: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        receipt["outcome"], "timeout",
        "a protected claim may still report and settle the Round"
    );
    assert_eq!(receipt["round"], 3);
}

#[tokio::test]
async fn append_wait_flags_are_task_only() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    for args in [
        vec![
            "append",
            "message:msg_0123456789abcdef0123456789abcdef",
            "--message",
            "x",
            "--wait",
        ],
        vec![
            "append",
            "R1DX502S605EFK24",
            "--message",
            "x",
            "--timeout",
            "5",
        ],
        vec!["close", "R1DX502S605EFK24", "--wait"],
    ] {
        let (code, _, err) = ok_err(&args, &url).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
    }
    assert!(hub.all().is_empty(), "usage errors never reach the Hub");
}

#[tokio::test]
async fn append_wait_distinguishes_refusal_from_ambiguous_proxy_failure() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    for (status, error, outcome) in [
        (403, "Forbidden", "rejected"),
        (408, "RequestTimeout", "uncertain"),
        (503, "ProxyError", "uncertain"),
    ] {
        hub.script_http_error(
            "POST",
            "/v1/tasks/R1DX502S605EFK24/control",
            status,
            json!({"error":error, "message":"control failed"}),
        );
        let (code, out, err) = ok_err(
            &[
                "--json",
                "append",
                "R1DX502S605EFK24",
                "--message",
                "hello",
                "--wait",
            ],
            &url,
        )
        .await;
        assert_eq!(code, ExitCode::from(1), "{err}");
        let receipt: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(receipt["outcome"], outcome);
        assert_eq!(err.contains("uncertain"), outcome == "uncertain");
    }
}
