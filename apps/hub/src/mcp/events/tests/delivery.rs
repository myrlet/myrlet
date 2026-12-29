use super::*;

async fn claimed_task(
    store: &HubStore,
    key: &str,
    title: &str,
) -> (WorkerId, String, protocol::TaskId) {
    let (worker_id, credential) = enroll_worker(store, ADMIN_WORKER_ID).await;
    let definition: TaskDefinition =
        serde_json::from_value(json!({ "title": title, "prompt": "do the thing" })).unwrap();
    let task_id = store
        .create_task(key.into(), definition, Coordinator::admin(), now_ms())
        .await
        .unwrap()
        .0
        .id;
    store
        .claim_task(
            worker_id.clone(),
            ClaimTaskRequest {
                task_id: task_id.clone(),
                slot_id: "slot-1".into(),
                executor_kind: None,
                capabilities: Vec::new(),
            },
            now_ms(),
        )
        .await
        .unwrap();
    (worker_id, credential, task_id)
}

#[tokio::test]
async fn unified_dispatcher_delivers_dynamic_standard_webhook_and_records_receipt() {
    let mock = MockCallback::start().await;
    let test = test_state(fast_timing()).await;
    let secret = signing_secret(3);
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params("worker.offline", json!({}), mock.url(), &secret),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    let subscription_id = response["result"]["id"].as_str().unwrap().to_owned();
    assert_eq!(mock.hits(), 1);
    mock.set_behavior(CallbackBehavior::Status(200));

    let worker_id = WorkerId::new(ADMIN_WORKER_ID).unwrap();
    let occurred_at_ms = 1_797_843_350_303_i64;
    test.state.notify(EventOccurrence::worker_offline(
        worker_id.clone(),
        occurred_at_ms,
    ));
    wait_for_hits(&mock, 2).await;
    let requests = mock.requests();
    let delivery = &requests[1];
    assert_eq!(
        delivery
            .headers
            .get(MCP_SUBSCRIPTION_ID_HEADER)
            .unwrap()
            .to_str()
            .unwrap(),
        subscription_id
    );
    let body: Value = serde_json::from_slice(&delivery.body).unwrap();
    assert_eq!(body["name"], "worker.offline");
    assert_eq!(body["timestamp"], format_rfc3339_utc(occurred_at_ms));
    assert_eq!(body["cursor"], Value::Null);
    assert_eq!(body["data"]["worker_id"], worker_id.as_str());
    assert_eq!(
        body["data"]["offline_at"],
        format_rfc3339_utc(occurred_at_ms)
    );
    let webhook_id = delivery.assert_signature(3);
    assert_eq!(webhook_id, body["eventId"].as_str().unwrap());
    let receipt = wait_for_receipt(&test, &subscription_id).await;
    assert_eq!(receipt.webhook_id, subscription_id);
    assert_eq!(receipt.event_type, "worker.offline");
    assert_eq!(receipt.attempts, 1);
    assert_eq!(receipt.status_code, Some(200));
}

#[tokio::test]
async fn static_and_dynamic_targets_share_one_dispatcher_and_event_id() {
    let static_mock = MockCallback::start().await;
    let dynamic_mock = MockCallback::start().await;
    let static_entry: RawWebhook = serde_saphyr::from_str(&format!(
        "id: static\nurl: {}\nevents: [worker.offline]\n",
        static_mock.url()
    ))
    .unwrap();
    let static_webhook = validate(vec![static_entry]).unwrap();
    let test = test_state_with(static_webhook, fast_timing(), Duration::from_millis(150)).await;
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params(
            "worker.offline",
            json!({}),
            dynamic_mock.url(),
            &signing_secret(4),
        ),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    assert_eq!(dynamic_mock.hits(), 1);
    static_mock.set_behavior(CallbackBehavior::Status(200));
    dynamic_mock.set_behavior(CallbackBehavior::Status(200));

    let worker_id = WorkerId::new(ADMIN_WORKER_ID).unwrap();
    test.state.notify(EventOccurrence::worker_offline(
        worker_id,
        1_797_843_350_303,
    ));
    wait_for_hits(&static_mock, 1).await;
    wait_for_hits(&dynamic_mock, 2).await;
    let static_body: Value = serde_json::from_slice(&static_mock.requests()[0].body).unwrap();
    let dynamic_body: Value = serde_json::from_slice(&dynamic_mock.requests()[1].body).unwrap();
    assert_eq!(static_body, dynamic_body);
    assert_eq!(
        static_mock.requests()[0].headers.get(WEBHOOK_ID_HEADER),
        dynamic_mock.requests()[1].headers.get(WEBHOOK_ID_HEADER)
    );
    assert_eq!(
        static_mock.requests()[0]
            .headers
            .get(MCP_SUBSCRIPTION_ID_HEADER),
        None
    );
    assert!(dynamic_mock.requests()[1]
        .headers
        .get(MCP_SUBSCRIPTION_ID_HEADER)
        .is_some());
}

#[tokio::test]
async fn task_failed_delivery_carries_no_diagnostics() {
    let mock = MockCallback::start().await;
    let test = test_state(fast_timing()).await;
    let (_worker_id, _credential, task_id) =
        claimed_task(&test.state.store, "failed-task", "Fail").await;
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params(
            "task.failed",
            json!({ "task_id": task_id.as_str() }),
            mock.url(),
            &signing_secret(17),
        ),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    mock.set_behavior(CallbackBehavior::Status(200));
    test.state.notify(EventOccurrence::task_failed(
        SpaceId::new("general"),
        task_id.clone(),
        1_797_843_350_303,
    ));
    wait_for_hits(&mock, 2).await;
    let requests = mock.requests();
    let body: Value = serde_json::from_slice(&requests[1].body).unwrap();
    assert_eq!(body["name"], "task.failed");
    assert_eq!(body["data"]["task_id"], task_id.as_str());
    assert_eq!(body["data"]["space_id"], "general");
    assert_eq!(body["data"]["failure_category"], "terminated");
    assert!(!String::from_utf8_lossy(&requests[1].body).contains("diagnostic"));
}
