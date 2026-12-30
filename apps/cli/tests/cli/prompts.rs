//! Scoped Prompt management: `list prompts`, `show`, `update`, and `delete`.

use crate::support::*;
use protocol::DEFAULT_HUB_PROMPT;

#[tokio::test]
async fn prompt_crud_sends_the_canonical_routes_and_bodies() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (raw, _) = ok(&["--json", "list", "prompts"], &url).await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["prompts"][0]["id"], "hub");
    assert_eq!(value["prompts"][0]["name"], "myrlet");
    assert_eq!(
        value["prompts"][0]["byteLength"].as_u64(),
        Some(DEFAULT_HUB_PROMPT.len() as u64)
    );
    assert_eq!(value["prompts"][0]["isDefault"], true);
    assert!(value["prompts"][0].get("text").is_none());
    assert_eq!(hub.all().pop().unwrap().path, "/v1/prompts");

    let (human, _) = ok(&["list", "prompts"], &url).await;
    assert!(human.contains("SOURCE"), "{human}");
    assert!(human.contains("Myrlet default"), "{human}");

    // The default `show` prints the Markdown text verbatim, with no decoration.
    let (text, _) = ok(&["show", "prompt:hub"], &url).await;
    assert_eq!(text, DEFAULT_HUB_PROMPT);
    assert_eq!(hub.all().pop().unwrap().path, "/v1/prompts/hub");

    let (raw, _) = ok(&["--json", "show", "prompt:space:myrlet"], &url).await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["text"], "Review safely.");
    assert_eq!(
        value["isDefault"], false,
        "only the unedited hub scope is the shipped default"
    );
    assert_eq!(hub.all().pop().unwrap().path, "/v1/prompts/space:myrlet");

    let dir = tempfile::tempdir().unwrap();
    let prompt_file = dir.path().join("myrlet.md");
    std::fs::write(&prompt_file, "# Space\n\nReview v2.\n").unwrap();
    ok(
        &[
            "--json",
            "update",
            "prompt:space:myrlet",
            "--file",
            prompt_file.to_str().unwrap(),
        ],
        &url,
    )
    .await;
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "PUT");
    assert_eq!(recorded.path, "/v1/prompts/space:myrlet");
    assert_eq!(recorded.body["text"], "# Space\n\nReview v2.\n");
    assert_eq!(
        recorded.authorization.as_deref(),
        Some("Bearer admin-token")
    );

    let (raw, _) = ok(
        &["--json", "delete", "prompt:worker:0000000000000000"],
        &url,
    )
    .await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["removed"], true);
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "DELETE");
    assert_eq!(recorded.path, "/v1/prompts/worker:0000000000000000");
}

#[tokio::test]
async fn prompt_writes_require_admin_and_never_fall_back_to_a_worker() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let dir = tempfile::tempdir().unwrap();
    let prompt_file = dir.path().join("hub.md");
    std::fs::write(&prompt_file, "# Hub\n").unwrap();

    for args in [vec!["list", "prompts"], vec!["show", "prompt:hub"]] {
        // Reads are Owner or Admin, so the Worker credential is allowed; the stub accepts.
        let (code, _, err) = run_with_home(&args, &url, None, home.path()).await;
        assert_eq!(code, ExitCode::SUCCESS, "{args:?}: {err}");
    }

    for args in [
        vec![
            "update",
            "prompt:hub",
            "--file",
            prompt_file.to_str().unwrap(),
        ],
        vec!["delete", "prompt:hub"],
        vec![
            "update",
            "prompt:review",
            "--file",
            prompt_file.to_str().unwrap(),
        ],
        vec!["delete", "prompt:review"],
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
        "an Admin-only Prompt write never sends a Worker credential"
    );
}

#[tokio::test]
async fn malformed_prompt_files_are_runtime_errors() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (code, _, err) = ok_err(
        &["update", "prompt:hub", "--file", "/nonexistent/prompt.md"],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(err.contains("could not be read"), "{err}");
    assert!(
        hub.all().is_empty(),
        "nothing is sent for an unreadable file"
    );
}

#[tokio::test]
async fn named_prompt_crud_uses_the_same_routes_and_verbatim_text() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (text, _) = ok(&["show", "prompt:review"], &url).await;
    assert_eq!(text, "Review safely.");
    assert_eq!(hub.all().pop().unwrap().path, "/v1/prompts/review");

    let (raw, _) = ok(&["--json", "show", "prompt:review"], &url).await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["id"], "review");
    assert_eq!(value["name"], "review");
    assert_eq!(value["text"], "Review safely.");
    assert_eq!(value["isDefault"], false);
    assert_eq!(hub.all().pop().unwrap().path, "/v1/prompts/review");

    let dir = tempfile::tempdir().unwrap();
    let prompt_file = dir.path().join("review.md");
    let updated_text = "# Review\n\nCheck every edge.\n";
    std::fs::write(&prompt_file, updated_text).unwrap();
    let (raw, _) = ok(
        &[
            "--json",
            "update",
            "prompt:review",
            "--file",
            prompt_file.to_str().unwrap(),
        ],
        &url,
    )
    .await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["id"], "review");
    assert_eq!(value["name"], "review");
    assert_eq!(value["text"], updated_text);
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "PUT");
    assert_eq!(recorded.path, "/v1/prompts/review");
    assert_eq!(recorded.body["text"], updated_text);
    assert_eq!(
        recorded.authorization.as_deref(),
        Some("Bearer admin-token")
    );

    let (raw, _) = ok(&["--json", "delete", "prompt:review"], &url).await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["id"], "review");
    assert_eq!(value["removed"], true);
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "DELETE");
    assert_eq!(recorded.path, "/v1/prompts/review");
}

#[tokio::test]
async fn reserved_and_malformed_prompt_keys_never_reach_the_hub() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let long_key = "k".repeat(protocol::MAX_PROMPT_KEY_CHARS + 1);
    for target in [
        "prompt:space".to_string(),
        "prompt:worker".to_string(),
        "prompt:Review".to_string(),
        "prompt:-review".to_string(),
        "prompt:review:extra".to_string(),
        "prompt:space:".to_string(),
        "prompt:worker:foo".to_string(),
        format!("prompt:{long_key}"),
    ] {
        for verb in ["show", "delete"] {
            let (code, _, err) = ok_err(&[verb, &target], &url).await;
            assert_eq!(code, ExitCode::from(2u8), "{verb} {target}: {err}");
            assert!(err.contains("Prompt ID"), "{verb} {target}: {err}");
        }
    }
    assert!(hub.all().is_empty(), "invalid Prompt IDs must not be sent");
}

#[tokio::test]
async fn brief_composes_only_requested_reads() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (raw, _) = ok(&["brief", "--json"], &url).await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["hubPrompt"]["text"], DEFAULT_HUB_PROMPT);
    assert_eq!(value["spaces"][0]["id"], "general");
    assert_eq!(value["roles"][0]["name"], "reviewer");
    assert_eq!(value["stats"]["workers"]["online"], 1);
    assert_eq!(value.as_object().unwrap().len(), 4);
    assert_eq!(hub.all().len(), 4);

    let (human, _) = ok(&["brief", "--space", "ops"], &url).await;
    assert!(human.contains("prompt:space:ops\nReview safely."));
    assert!(human.contains("doc:space:ops:memory\n# Board memory"));
    assert!(human.contains("doc:space:ops:board\n# Board memory"));
    assert_eq!(hub.all().len(), 11);
    assert!(hub.all().iter().all(|request| request.method == "GET"));
}

#[tokio::test]
async fn brief_owner_includes_only_a_configured_prompt() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (human, _) = ok(&["brief", "--owner", "--space", "ops"], &url).await;
    assert!(human.contains("# prompt:owner\nReview safely."));
    assert!(human.contains("# prompt:space:ops\nReview safely."));

    let args = ["brief", "--owner", "--json"];
    let (raw, _) = ok(&args, &url).await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["ownerPrompt"]["id"], "owner");

    hub.script_http_error("GET", "/v1/prompts/owner", 404, Value::Null);
    let (raw, _) = ok(&args, &url).await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert!(value.get("ownerPrompt").is_none());
}

#[tokio::test]
async fn brief_omits_unavailable_space_records_but_surfaces_server_errors() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let args = ["brief", "--space", "ops", "--json"];
    hub.script_http_error("GET", "/v1/prompts/space:ops", 404, Value::Null);
    hub.script_http_error("GET", "/v1/documents/space:ops:memory", 403, Value::Null);
    hub.script_http_error("GET", "/v1/documents/space:ops:board", 404, Value::Null);
    let (raw, _) = ok(&args, &url).await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert!(value.get("spacePrompt").is_none());
    assert!(value.get("memory").is_none());
    assert!(value.get("board").is_none());
    assert_eq!(value["hubPrompt"]["text"], DEFAULT_HUB_PROMPT);

    hub.script_http_error("GET", "/v1/documents/space:ops:board", 500, Value::Null);
    let (code, stdout, _) = run(&args, Some(&url), Some("t")).await;
    assert_ne!(code, ExitCode::SUCCESS);
    assert!(stdout.is_empty());
}
