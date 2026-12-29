//! Fleet and settled waits over authoritative Task summaries.

use std::time::Duration;

use super::*;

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
        wait_while(|| task_list_reads(&hub) == 0).await;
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
        json!([{ "id": id, "status": "idle" }])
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
        wait_while(|| task_list_reads(&hub) == 0).await;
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
        wait_while(|| task_reads(&hub, id) == 0).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        hub.task_settled.lock().unwrap().insert(id.to_string(), 2);
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{ "id": id, "round": 2 }]));
    assert_eq!(decision["remaining"], json!([]));
}
