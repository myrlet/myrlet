//! Live Task control: `tasks pause|resume|append|control`.

use crate::support::*;

fn last(hub: &Hub) -> Recorded {
    hub.all().pop().expect("a request was sent")
}

#[tokio::test]
async fn pause_sends_one_request_with_a_generated_or_explicit_request_id() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (human, _) = ok(&["pause", "task_01"], &url).await;
    assert!(human.contains("Outcome: accepted"), "{human}");
    assert!(human.contains("Condition: paused"), "{human}");
    assert!(human.contains("WaitRemaining: 90s"), "{human}");
    let request = last(&hub);
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/v1/tasks/task_01/control");
    assert_eq!(request.key, None, "requestId is the idempotency key");
    assert_eq!(request.body["operation"], "pause");
    let generated = request.body["requestId"].as_str().unwrap().to_owned();
    assert!(
        generated.starts_with("cli_") && generated.len() <= 64,
        "{generated}"
    );
    assert!(request.body.get("message").is_none());

    let (json_out, _) = ok(
        &["--json", "pause", "task_01", "--request-id", "req_again"],
        &url,
    )
    .await;
    let reply: Value = serde_json::from_str(&json_out).unwrap();
    assert_eq!(reply["requestId"], "req_again");
    assert_eq!(reply["outcome"], "accepted");
    assert_eq!(last(&hub).body["requestId"], "req_again");
}

#[tokio::test]
async fn append_and_resume_carry_their_message_and_delivery() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (human, _) = ok(
        &["append", "task_01", "--message", "Also the changelog."],
        &url,
    )
    .await;
    assert!(human.contains("Reason: heldByWorker"), "{human}");
    assert!(human.contains("Delivery: followUp"), "{human}");
    let request = last(&hub);
    assert_eq!(request.body["operation"], "append");
    assert_eq!(request.body["message"], "Also the changelog.");
    assert_eq!(request.body["delivery"], "followUp");

    let _ = ok(&["append", "task_01", "--message", "now", "--steer"], &url).await;
    assert_eq!(last(&hub).body["delivery"], "steer");

    // A non-accepted mutating outcome prints the reply and exits 1.
    let (code, out, err) = ok_err(&["resume", "task_01", "--message", "go on"], &url).await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(out.contains("Outcome: rejected"), "{out}");
    assert!(
        err.contains("resume was not accepted: rejected (notPaused)"),
        "{err}"
    );
    let request = last(&hub);
    assert_eq!(request.body["operation"], "resume");
    assert_eq!(request.body["message"], "go on");
    assert!(request.body.get("delivery").is_none());
}

#[tokio::test]
async fn control_reads_the_live_status() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (human, _) = ok(&["control", "task_01"], &url).await;
    assert!(human.contains("Operation: status"), "{human}");
    assert!(
        human.contains("Messages: 0 queued in the Harness, 1 held by the Worker"),
        "{human}"
    );
    let request = last(&hub);
    assert_eq!(request.method, "GET");
    assert_eq!(request.path, "/v1/tasks/task_01/control");
}

#[tokio::test]
async fn malformed_control_arguments_are_usage_errors_and_send_nothing() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    for args in [
        vec!["append", "task_01"],
        vec!["append", "task_01", "--message", "   "],
        vec!["pause", "task_01", "--message", "x"],
        vec!["pause", "task_01", "--request-id", "has space"],
        vec!["resume", "task_01", "--steer"],
        vec!["control", "task_01", "--request-id", "r"],
        vec!["pause"],
    ] {
        let (code, _, err) = ok_err(&args, &url).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
    }
    assert!(hub.all().is_empty(), "no request reaches the Hub");
}
