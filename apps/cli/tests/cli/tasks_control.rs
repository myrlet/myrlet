//! Live Task append: `tasks append`.

use crate::support::*;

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
    assert!(human.contains("Reason: heldByWorker"), "{human}");
    assert!(human.contains("Delivery: followUp"), "{human}");
    let request = last(&hub);
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/v1/tasks/R1DX502S605EFK24/control");
    assert_eq!(request.key, None, "requestId is the idempotency key");
    assert_eq!(request.body["operation"], "append");
    assert_eq!(request.body["message"], "Also the changelog.");
    assert_eq!(request.body["delivery"], "followUp");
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
            "--steer",
            "--request-id",
            "req_again",
        ],
        &url,
    )
    .await;
    let reply: Value = serde_json::from_str(&json_out).unwrap();
    assert_eq!(reply["requestId"], "req_again");
    assert_eq!(reply["outcome"], "accepted");
    let request = last(&hub);
    assert_eq!(request.body["requestId"], "req_again");
    assert_eq!(request.body["delivery"], "steer");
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
        // Removed commands are unknown, never sent.
        vec!["pause", "R1DX502S605EFK24"],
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
    assert_eq!(reply["requestId"], "req_close");
    assert_eq!(reply["outcome"], "accepted");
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
    ] {
        let (code, _, err) = ok_err(&args, &url).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
    }
    assert!(hub.all().is_empty(), "no request reaches the Hub");
}
