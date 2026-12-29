use super::*;

#[tokio::test]
async fn authentication_runs_before_any_body_is_parsed() {
    let hub = start().await;
    let malformed = hub
        .request("POST", "/v1/inbox", None, Some("k"), Some("{"))
        .await;
    assert_eq!(malformed.0, 401, "{}", malformed.1);
    assert_eq!(malformed.1["error"], "Unauthorized");

    let unknown_query = hub.get_as("/v1/inbox?bogus=1", "not-a-credential").await;
    assert_eq!(unknown_query.0, 401);
}

#[tokio::test]
async fn worker_sender_needs_its_own_claimed_task_and_cannot_read_shared_inbox() {
    let hub = start().await;
    let (_worker_id, credential, _socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "inbox-task").await;

    let created = create_message(
        &hub,
        &credential,
        "k1",
        json!({ "markdown": "hello", "taskId": task_id }),
    )
    .await;
    assert_eq!(created["markdown"], "hello");
    assert_eq!(created["taskId"], task_id);
    assert_eq!(created["senderWorkerId"], _worker_id);
    assert!(created["readAtMs"].is_null());
    assert!(created.get("decision").is_none());
    assert!(created.get("answer").is_none());
    assert!(created.get("withdrawnAtMs").is_none());
    let message_id = created["id"].as_str().unwrap().to_owned();
    assert!(message_id.starts_with("msg_"), "{message_id}");

    // Without a Task reference a worker-tier sender is refused.
    let unreferenced = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("k2"),
            Some(r#"{"markdown":"no task"}"#),
        )
        .await;
    assert_eq!(unreferenced.0, 400, "{}", unreferenced.1);

    // The caller cannot supply or override the authenticated Worker identity.
    let forged = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("forged"),
            Some(
                &json!({
                    "markdown": "forged",
                    "taskId": task_id,
                    "senderWorkerId": "0000000000000000",
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(forged.0, 400, "{}", forged.1);

    // A Task it did not claim is concealed, not revealed.
    let unclaimed = queued_task(&hub, "other-task", "Other").await;
    let foreign = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("k3"),
            Some(&json!({ "markdown": "x", "taskId": unclaimed }).to_string()),
        )
        .await;
    assert_eq!(foreign.0, 404, "{}", foreign.1);
    assert_eq!(foreign.1["error"], "NotFound");

    // Ordinary Worker-tier callers cannot read or answer the shared Inbox, including
    // messages they sent themselves.
    for (method, path, key, body) in [
        ("GET", "/v1/inbox".to_owned(), None, None),
        ("GET", format!("/v1/inbox/{message_id}"), None, None),
        ("GET", "/v1/inbox/summary".to_owned(), None, None),
        (
            "POST",
            format!("/v1/inbox/{message_id}/answer"),
            Some("answer-worker".to_owned()),
            Some(r#"{"text":"nope"}"#.to_owned()),
        ),
    ] {
        let denied = hub
            .request(
                method,
                &path,
                Some(&credential),
                key.as_deref(),
                body.as_deref(),
            )
            .await;
        assert_eq!(denied.0, 403, "{method} {path}: {}", denied.1);
        assert_eq!(
            denied.1["error"], "Forbidden",
            "{method} {path}: {}",
            denied.1
        );
    }

    // Admin reads everything; reads never mark the message.
    let admin_read = hub.get_admin(&format!("/v1/inbox/{message_id}")).await;
    assert_eq!(admin_read.0, 200, "{}", admin_read.1);
    assert!(admin_read.1["readAtMs"].is_null());
}

#[tokio::test]
async fn only_admin_marks_and_content_never_edits() {
    let hub = start().await;
    let (_worker_id, credential, _socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "inbox-task").await;
    let created = create_message(
        &hub,
        &credential,
        "c1",
        json!({ "markdown": "note", "taskId": task_id }),
    )
    .await;
    let id = created["id"].as_str().unwrap().to_owned();

    let worker_mark = hub
        .request(
            "PATCH",
            &format!("/v1/inbox/{id}"),
            Some(&credential),
            Some("m1"),
            Some(r#"{"read":true}"#),
        )
        .await;
    assert_eq!(worker_mark.0, 403, "{}", worker_mark.1);
    assert_eq!(worker_mark.1["error"], "Forbidden");

    // A missing message ID returns the same Admin-only refusal, not an existence-revealing 404.
    let missing_mark = hub
        .request(
            "PATCH",
            "/v1/inbox/msg_00000000000000000000000000000000",
            Some(&credential),
            Some("m-missing"),
            Some(r#"{"read":true}"#),
        )
        .await;
    assert_eq!(missing_mark.0, 403, "{}", missing_mark.1);
    assert_eq!(missing_mark.1["error"], "Forbidden");

    let admin_write = hub
        .post_admin(
            "/v1/inbox",
            Some("admin-send"),
            Some(&json!({ "markdown": "admin cannot send", "taskId": task_id }).to_string()),
        )
        .await;
    assert_eq!(admin_write.0, 403, "{}", admin_write.1);

    let admin_mark = hub
        .request(
            "PATCH",
            &format!("/v1/inbox/{id}"),
            Some(ADMIN),
            Some("mark"),
            Some(r#"{"read":true}"#),
        )
        .await;
    assert_eq!(admin_mark.0, 200, "{}", admin_mark.1);
    assert!(admin_mark.1["readAtMs"].is_i64(), "{}", admin_mark.1);

    // Inbox content is immutable after creation: replace and append are rejected.
    for body in [r#"{"markdown":"note v2"}"#, r#"{"append":"more"}"#] {
        let edited = hub
            .request(
                "PATCH",
                &format!("/v1/inbox/{id}"),
                Some(&credential),
                Some("edit"),
                Some(body),
            )
            .await;
        assert_eq!(edited.0, 400, "{body}: {}", edited.1);
    }
    let unchanged = hub.get_admin(&format!("/v1/inbox/{id}")).await;
    assert_eq!(unchanged.1["markdown"], "note");
    assert!(unchanged.1["readAtMs"].is_i64());
    assert!(unchanged.1.get("updatedAtMs").is_none());

    // Exactly one member is required and unknown fields are rejected.
    for body in [
        r#"{"read":false,"markdown":"a"}"#,
        r#"{"read":false,"withdraw":true}"#,
        r#"{"withdraw":false}"#,
        r#"{"sender":"x"}"#,
    ] {
        let bad = hub
            .request(
                "PATCH",
                &format!("/v1/inbox/{id}"),
                Some(&credential),
                Some("bad"),
                Some(body),
            )
            .await;
        assert_eq!(bad.0, 400, "{body}: {}", bad.1);
    }
}

#[tokio::test]
async fn owner_senders_must_claim_the_task_too() {
    let hub = start().await;
    let (owner_id, credential) = pair_owner(&hub).await;
    let (mut socket, connection) = hub.connect(&owner_id, &credential).await;
    hub.approve(&owner_id).await;

    let readable = queued_task(&hub, "owner-readable", "Readable").await;
    let unrelated = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("owner-unrelated"),
            Some(&json!({ "markdown": "standalone", "taskId": readable }).to_string()),
        )
        .await;
    assert_eq!(unrelated.0, 404, "{}", unrelated.1);
    assert_eq!(unrelated.1["error"], "NotFound");

    let missing = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("owner-missing"),
            Some(r#"{"markdown":"no task"}"#),
        )
        .await;
    assert_eq!(missing.0, 400, "{}", missing.1);

    let wakeup = read_frame(&mut socket).await;
    assert_eq!(wakeup["kind"], "hub.wakeup");
    assert_eq!(wakeup["payload"]["taskId"], readable);
    let claim = json!({"taskId": readable, "slotId": "slot-1"}).to_string();
    let claimed = hub
        .post_worker("/v1/worker/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);

    let created = create_message(
        &hub,
        &credential,
        "owner-claimed",
        json!({ "markdown": "claimed", "taskId": readable }),
    )
    .await;
    assert_eq!(created["senderWorkerId"], owner_id);
    assert_eq!(created["taskId"], readable);
}

#[tokio::test]
async fn malformed_message_ids_and_blank_content_are_invalid_input() {
    let hub = start().await;
    assert_eq!(hub.get_admin("/v1/inbox/not-an-id").await.0, 400);
    let blank = hub
        .post_admin("/v1/inbox", Some("k"), Some(r#"{"markdown":"  "}"#))
        .await;
    assert_eq!(blank.0, 400, "{}", blank.1);

    let (_worker_id, credential, _socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "inbox-task").await;
    let blank = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("k"),
            Some(&json!({ "markdown": "  ", "taskId": task_id }).to_string()),
        )
        .await;
    assert_eq!(blank.0, 400, "{}", blank.1);
    assert_eq!(blank.1["error"], "InvalidInput");
}

#[tokio::test]
async fn shared_read_marker_round_trips_for_every_global_reader() {
    let hub = start().await;
    let (_sender_worker, sender_credential, _socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "inbox-shared-read").await;
    let (_owner_worker, owner_worker_credential) = owner_credentials(&hub).await;
    let readonly = api_credential(&hub, "readonly").await;
    let owner_api = api_credential(&hub, "owner").await;
    let readers: [&str; 4] = [
        ADMIN,
        owner_worker_credential.as_str(),
        readonly.as_str(),
        owner_api.as_str(),
    ];

    let notice = create_message(
        &hub,
        &sender_credential,
        "shared-read-notice",
        json!({"markdown": "FYI", "taskId": task_id}),
    )
    .await;
    let notice_id = notice["id"].as_str().unwrap().to_owned();
    let decision = create_decision(
        &hub,
        &sender_credential,
        &task_id,
        "shared-read-decision",
        json!([{"id": "ok", "label": "OK"}]),
    )
    .await;
    let decision_id = decision["id"].as_str().unwrap().to_owned();

    // Every global reader sees the same two rows; reads never set the shared marker.
    for token in readers {
        let page = hub.get_as("/v1/inbox?limit=20", token).await;
        assert_eq!(page.0, 200, "{}", page.1);
        assert_eq!(page.1["messages"].as_array().unwrap().len(), 2);
        for message in page.1["messages"].as_array().unwrap() {
            assert!(message["readAtMs"].is_null(), "{token}: {message}");
        }
        let detail = hub.get_as(&format!("/v1/inbox/{decision_id}"), token).await;
        assert_eq!(detail.0, 200, "{}", detail.1);
        assert!(detail.1["readAtMs"].is_null());
        let summary = hub.get_as("/v1/inbox/summary", token).await;
        assert_eq!(summary.0, 200, "{}", summary.1);
        assert_eq!(summary.1["tasks"][0]["pendingDecisionCount"], 1);
        assert_eq!(summary.1["tasks"][0]["unreadNoticeCount"], 1);
    }

    // Only Admin sets or clears the shared marker; readonly cannot answer either.
    for token in readers {
        if token == ADMIN {
            continue;
        }
        let denied = hub
            .request(
                "PATCH",
                &format!("/v1/inbox/{notice_id}"),
                Some(token),
                Some("not-admin-marker"),
                Some(r#"{"read":true}"#),
            )
            .await;
        assert_eq!(denied.0, 403, "{token}: {}", denied.1);
    }
    let readonly_answer = hub
        .request(
            "POST",
            &format!("/v1/inbox/{decision_id}/answer"),
            Some(&readonly),
            Some("readonly-answer"),
            Some(r#"{"choiceId":"ok"}"#),
        )
        .await;
    assert_eq!(readonly_answer.0, 403, "{}", readonly_answer.1);

    let mut admin_stream = open_events(&hub, ADMIN).await;
    let mut owner_stream = open_events(&hub, &owner_worker_credential).await;

    // Admin set: one stamp is shared by every reader and published as an invalidation.
    let marked = hub
        .request(
            "PATCH",
            &format!("/v1/inbox/{notice_id}"),
            Some(ADMIN),
            Some("shared-mark"),
            Some(r#"{"read":true}"#),
        )
        .await;
    assert_eq!(marked.0, 200, "{}", marked.1);
    let stamp = marked.1["readAtMs"].as_i64().expect("readAtMs");
    for stream in [&mut admin_stream, &mut owner_stream] {
        let event = stream
            .next(Duration::from_secs(2))
            .await
            .expect("marker invalidation")
            .expect("event frame");
        assert_eq!(event["kind"], "inbox.changed");
        assert_eq!(event["payload"], json!({}));
    }
    for token in readers {
        let detail = hub.get_as(&format!("/v1/inbox/{notice_id}"), token).await;
        assert_eq!(detail.0, 200, "{}", detail.1);
        assert_eq!(detail.1["readAtMs"], stamp, "{token}");
        let list = hub.get_as("/v1/inbox?limit=20", token).await;
        let listed = list.1["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["id"] == notice_id.as_str())
            .expect("notice listed");
        assert_eq!(listed["readAtMs"], stamp, "{token}");
        let summary = hub.get_as("/v1/inbox/summary", token).await;
        assert_eq!(summary.1["tasks"][0]["pendingDecisionCount"], 1);
        assert_eq!(summary.1["tasks"][0]["unreadNoticeCount"], 0);
    }
    // Marking the notice read never marks or resolves the pending decision.
    let pending = hub
        .get_as(&format!("/v1/inbox/{decision_id}"), &readonly)
        .await;
    assert_eq!(pending.0, 200, "{}", pending.1);
    assert!(pending.1["readAtMs"].is_null());
    assert!(pending.1.get("answer").is_none());
    assert!(pending.1.get("withdrawnAtMs").is_none());

    // Admin clear: `read: false` removes the stamp for everyone and re-surfaces the notice.
    let cleared = hub
        .request(
            "PATCH",
            &format!("/v1/inbox/{notice_id}"),
            Some(ADMIN),
            Some("shared-clear"),
            Some(r#"{"read":false}"#),
        )
        .await;
    assert_eq!(cleared.0, 200, "{}", cleared.1);
    assert!(cleared.1["readAtMs"].is_null());
    for stream in [&mut admin_stream, &mut owner_stream] {
        let event = stream
            .next(Duration::from_secs(2))
            .await
            .expect("clear invalidation")
            .expect("event frame");
        assert_eq!(event["kind"], "inbox.changed");
        assert_eq!(event["payload"], json!({}));
    }
    for token in readers {
        let detail = hub.get_as(&format!("/v1/inbox/{notice_id}"), token).await;
        assert_eq!(detail.0, 200, "{}", detail.1);
        assert!(detail.1["readAtMs"].is_null(), "{token}: {}", detail.1);
        let summary = hub.get_as("/v1/inbox/summary", token).await;
        assert_eq!(summary.1["tasks"][0]["pendingDecisionCount"], 1);
        assert_eq!(summary.1["tasks"][0]["unreadNoticeCount"], 1);
    }
}
