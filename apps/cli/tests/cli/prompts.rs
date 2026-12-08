//! Scoped Prompt management: `list prompts`, `show`, `update`, and `delete`.

use crate::support::*;
use myrlet_protocol::DEFAULT_HUB_PROMPT;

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
        &["--json", "delete", "prompt:worker:wkr_000000000000"],
        &url,
    )
    .await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["removed"], true);
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "DELETE");
    assert_eq!(recorded.path, "/v1/prompts/worker:wkr_000000000000");
}

#[tokio::test]
async fn prompt_writes_require_admin_and_never_fall_back_to_a_worker() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer");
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
