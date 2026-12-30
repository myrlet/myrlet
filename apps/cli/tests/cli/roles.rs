//! Role (Task Blueprint) CRUD and submit --role/--handle CLI behavior.

use crate::support::*;

#[tokio::test]
async fn role_flags_preserve_omitted_fields_and_file_replaces() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    ok(
        &[
            "update",
            "role:reviewer",
            "--preferred-model",
            "group/codex",
        ],
        &url,
    )
    .await;
    let requests = hub.all();
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path, "/v1/roles/reviewer");
    assert_eq!(requests[1].method, "PUT");
    let body = &requests[1].body;
    assert_eq!(body["description"], "Reviews changes");
    assert_eq!(body["promptKey"], "review");
    assert_eq!(body["spaceId"], "general");
    assert_eq!(body["tags"], json!(["review"]));
    assert_eq!(body["routing"]["requiredCapabilities"], json!(["docker"]));
    assert_eq!(body["routing"]["preferredWorkerId"], "00000000000A0000");
    assert_eq!(body["routing"]["preferredExecutorKind"], "claude");
    assert_eq!(body["execution"]["preferredModel"], "group/codex");
    assert_eq!(body["execution"]["timeoutSeconds"], 1800);
    assert_eq!(body["execution"]["completionPolicy"], "manual");

    ok(
        &[
            "update",
            "role:reviewer",
            "--clear-preferred-worker",
            "--tag",
            "new",
        ],
        &url,
    )
    .await;
    let edit = hub.all().pop().unwrap();
    assert!(edit.body["routing"]["preferredWorkerId"].is_null());
    assert_eq!(edit.body["routing"]["preferredExecutorKind"], "claude");
    assert_eq!(edit.body["tags"], json!(["new"]));

    let file = temp_json("role-replace", r#"{"description":"New"}"#);
    let before = hub.all().len();
    ok(
        &[
            "update",
            "role:reviewer",
            "--file",
            file.path().to_str().unwrap(),
        ],
        &url,
    )
    .await;
    let requests = hub.all();
    assert_eq!(requests.len(), before + 1);
    assert_eq!(requests[before].method, "PUT");
    assert!(requests[before].body["promptKey"].is_null());
    assert_eq!(requests[before].body["tags"], json!([]));
}

#[tokio::test]
async fn role_list_show_create_update_and_delete_use_canonical_routes() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (raw, _) = ok(&["--json", "list", "roles"], &url).await;
    let list: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(list["roles"][0]["name"], "reviewer");
    assert_eq!(list["roles"][0]["promptKey"], "review");
    assert_eq!(hub.all().pop().unwrap().path, "/v1/roles");

    let (human, _) = ok(&["list", "roles"], &url).await;
    assert!(human.contains("PROMPT"), "{human}");
    assert!(human.contains("reviewer"), "{human}");

    let (raw, _) = ok(&["--json", "show", "role:reviewer"], &url).await;
    let shown: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(shown["name"], "reviewer");
    assert_eq!(shown["routing"]["preferredExecutorKind"], "claude");
    assert_eq!(hub.all().pop().unwrap().path, "/v1/roles/reviewer");

    let (human, _) = ok(&["show", "role:reviewer"], &url).await;
    assert!(human.contains("Role: reviewer"), "{human}");
    assert!(human.contains("CompletionPolicy: manual"), "{human}");

    let file = temp_json(
        "role-file",
        r#"{"description":"From file","promptKey":"review","tags":["team"],
            "routing":{"preferredExecutorKind":"codex"},
            "execution":{"completionPolicy":"manual","timeoutSeconds":900}}"#,
    );
    let (raw, _) = ok(
        &[
            "--json",
            "create",
            "role:pr-reviewer",
            "--file",
            file.path().to_str().unwrap(),
        ],
        &url,
    )
    .await;
    let created: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(created["name"], "pr-reviewer");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "PUT");
    assert_eq!(recorded.path, "/v1/roles/pr-reviewer");
    assert_eq!(recorded.body["description"], "From file");
    assert_eq!(recorded.body["promptKey"], "review");
    assert_eq!(recorded.body["routing"]["preferredExecutorKind"], "codex");
    assert_eq!(recorded.body["execution"]["completionPolicy"], "manual");
    assert_eq!(
        recorded.authorization.as_deref(),
        Some("Bearer admin-token")
    );

    let (raw, _) = ok(
        &[
            "--json",
            "create",
            "role:inline-reviewer",
            "--description",
            "Inline role",
            "--prompt-key",
            "review",
            "--space",
            "general",
            "--tag",
            "team",
            "--capability",
            "docker",
            "--preferred-executor-kind",
            "codex",
            "--preferred-model",
            "model-1",
            "--timeout-seconds",
            "300",
            "--completion-policy",
            "manual",
        ],
        &url,
    )
    .await;
    let created: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(created["name"], "inline-reviewer");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "PUT");
    assert_eq!(recorded.path, "/v1/roles/inline-reviewer");
    assert_eq!(recorded.body["description"], "Inline role");
    assert_eq!(recorded.body["promptKey"], "review");
    assert_eq!(recorded.body["spaceId"], "general");
    assert_eq!(recorded.body["tags"], json!(["team"]));
    assert_eq!(
        recorded.body["routing"]["requiredCapabilities"],
        json!(["docker"])
    );
    assert_eq!(recorded.body["routing"]["preferredExecutorKind"], "codex");
    assert_eq!(recorded.body["execution"]["preferredModel"], "model-1");
    assert_eq!(recorded.body["execution"]["timeoutSeconds"], 300);
    assert_eq!(recorded.body["execution"]["completionPolicy"], "manual");

    let (raw, _) = ok(
        &[
            "--json",
            "update",
            "role:pr-reviewer",
            "--description",
            "Updated inline",
        ],
        &url,
    )
    .await;
    let updated: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(updated["description"], "Updated inline");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "PUT");
    assert_eq!(recorded.path, "/v1/roles/pr-reviewer");
    assert_eq!(recorded.body["description"], "Updated inline");

    let (raw, _) = ok(&["--json", "delete", "role:pr-reviewer"], &url).await;
    let removed: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(removed["name"], "pr-reviewer");
    assert_eq!(removed["removed"], true);
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "DELETE");
    assert_eq!(recorded.path, "/v1/roles/pr-reviewer");
}

#[tokio::test]
async fn role_writes_require_admin_and_malformed_names_never_reach_the_hub() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    for args in [vec!["list", "roles"], vec!["show", "role:reviewer"]] {
        let (code, _, err) = run_with_home(&args, &url, None, home.path()).await;
        assert_eq!(code, ExitCode::SUCCESS, "{args:?}: {err}");
    }
    for args in [
        vec!["create", "role:reviewer", "--description", "x"],
        vec!["update", "role:reviewer", "--description", "x"],
        vec!["delete", "role:reviewer"],
    ] {
        let (code, _, err) = run_with_home(&args, &url, None, home.path()).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
        assert!(err.contains("Admin credential"), "{args:?}: {err}");
    }
    assert_eq!(
        hub.all()
            .iter()
            .filter(|request| request.method != "GET")
            .count(),
        0,
        "an Admin-only Role write never sends a Worker credential"
    );

    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let too_long = format!("role:{}", "a".repeat(protocol::MAX_ROLE_NAME_CHARS + 1));
    for target in [
        too_long.as_str(),
        "role:Bad",
        "role:-bad",
        "role:bad/x",
        "role:",
    ] {
        for verb in ["show", "delete"] {
            let (code, _, err) = ok_err(&[verb, target], &url).await;
            assert_eq!(code, ExitCode::from(2u8), "{verb} {target}: {err}");
            assert!(err.contains("Role name"), "{verb} {target}: {err}");
        }
    }
    assert!(hub.all().is_empty(), "invalid Role names must not be sent");
}

#[tokio::test]
async fn submit_role_and_handle_are_sent_and_reserved_handles_fail_locally() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (human, _) = ok(
        &[
            "submit",
            "--title",
            "Review",
            "--role",
            "reviewer",
            "--handle",
            "review-a",
            "--idempotency-key",
            "role-submit-1",
        ],
        &url,
    )
    .await;
    assert!(human.contains("Task:"), "{human}");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "POST");
    assert_eq!(recorded.path, "/v1/tasks");
    assert_eq!(recorded.key.as_deref(), Some("role-submit-1"));
    assert_eq!(recorded.body["title"], "Review");
    assert_eq!(recorded.body["role"], "reviewer");
    assert_eq!(recorded.body["handle"], "review-a");
    assert_eq!(recorded.body["prompt"], "");
    assert!(recorded.body.get("role").is_some());
    assert!(recorded.body.get("spaceId").is_none());
    assert!(recorded.body.get("routing").is_none());
    assert!(recorded.body.get("execution").is_none());

    // Explicit inline fields stay present so Hub can override the Role's defaults.
    let (_, _) = ok(
        &[
            "submit",
            "--title",
            "Explicit",
            "--role",
            "reviewer",
            "--space",
            "general",
            "--completion-policy",
            "auto",
            "--idempotency-key",
            "role-submit-explicit",
        ],
        &url,
    )
    .await;
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.body["spaceId"], "general");
    assert_eq!(recorded.body["execution"]["completionPolicy"], "auto");
    assert!(recorded.body.get("routing").is_none());

    // --file plus --role/--handle overrides the definition.
    let file = temp_json(
        "role-submit-file",
        r#"{"title":"From file","prompt":"body"}"#,
    );
    let _ = ok(
        &[
            "submit",
            "--file",
            file.path().to_str().unwrap(),
            "--role",
            "reviewer",
            "--handle",
            "review-b",
        ],
        &url,
    )
    .await;
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.body["title"], "From file");
    assert_eq!(recorded.body["role"], "reviewer");
    assert_eq!(recorded.body["handle"], "review-b");

    let before = hub.all().len();
    for handle in [
        "owner", "admin", "all", "task", "Bad", "-bad", "bad-", "a_b",
    ] {
        let (code, _, err) = ok_err(
            &[
                "submit", "--title", "T", "--prompt", "P", "--handle", handle,
            ],
            &url,
        )
        .await;
        assert_eq!(code, ExitCode::from(2u8), "{handle}: {err}");
        assert!(err.contains("handle"), "{handle}: {err}");
    }
    assert_eq!(
        hub.all().len(),
        before,
        "invalid handles must not reach the Hub"
    );
}

#[tokio::test]
async fn role_priority_flag_is_sent_and_displayed() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let _ = ok(
        &[
            "create",
            "role:reviewer",
            "--description",
            "Reviews changes",
            "--priority",
            "high",
        ],
        &url,
    )
    .await;
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "PUT");
    assert_eq!(recorded.body["priority"], "high");

    let _ = ok(
        &[
            "update",
            "role:pr-reviewer",
            "--description",
            "Updated",
            "--priority",
            "low",
        ],
        &url,
    )
    .await;
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "PUT");
    assert_eq!(recorded.body["priority"], "low");

    // The role fixture omits the priority, so the displayed default is normal.
    let (show, _) = ok(&["show", "role:pr-reviewer"], &url).await;
    assert!(show.contains("Priority: normal"), "{show}");

    let before = hub.all().len();
    let (code, _, err) = ok_err(&["create", "role:reviewer", "--priority", "urgent"], &url).await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.contains("--priority"), "{err}");
    assert_eq!(hub.all().len(), before);
}
