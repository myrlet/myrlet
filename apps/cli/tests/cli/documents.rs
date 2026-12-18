//! Coordinator Document CLI: `show doc:<id>` and `update doc:<id>`.

use crate::support::*;

#[tokio::test]
async fn document_show_and_update_use_the_canonical_routes_and_bodies() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    // Default show prints the Markdown verbatim.
    let (text, _) = ok(&["show", "doc:hub:memory"], &url).await;
    assert_eq!(text, "# Hub memory\n");
    assert_eq!(hub.all().pop().unwrap().path, "/v1/documents/hub:memory");

    let (raw, _) = ok(&["--json", "show", "doc:space:myrlet:board"], &url).await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["id"], "space:myrlet:board");
    assert_eq!(value["spaceId"], "myrlet");
    assert_eq!(value["revision"], 2);
    assert_eq!(value["markdown"], "# Board memory\n");
    assert_eq!(
        hub.all().pop().unwrap().path,
        "/v1/documents/space:myrlet:board"
    );

    let (raw, _) = ok(
        &["--json", "show", "doc:space:myrlet:memory", "--revisions"],
        &url,
    )
    .await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["revisions"].as_array().unwrap().len(), 2);
    assert_eq!(value["revisions"][0]["revision"], 2);
    assert_eq!(value["revisions"][1]["revision"], 1);
    assert_eq!(
        hub.all().pop().unwrap().path,
        "/v1/documents/space:myrlet:memory/revisions"
    );

    let (raw, _) = ok(
        &["--json", "show", "doc:hub:memory", "--revision", "1"],
        &url,
    )
    .await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["revision"], 1);
    assert_eq!(value["markdown"], "# hub:memory v1\n");
    assert_eq!(
        hub.all().pop().unwrap().path,
        "/v1/documents/hub:memory/revisions?revision=1"
    );
    let (text, _) = ok(&["show", "doc:hub:memory", "--revision", "1"], &url).await;
    assert_eq!(text, "# hub:memory v1\n");

    let dir = tempfile::tempdir().unwrap();
    let document_file = dir.path().join("memory.md");
    let content = "# Hub memory v3\n\n- note\n";
    std::fs::write(&document_file, content).unwrap();
    let (raw, _) = ok(
        &[
            "--json",
            "update",
            "doc:hub:memory",
            "--file",
            document_file.to_str().unwrap(),
            "--expected-revision",
            "2",
        ],
        &url,
    )
    .await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["id"], "hub:memory");
    assert_eq!(value["revision"], 3);
    assert_eq!(value["markdown"], content);
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "PUT");
    assert_eq!(recorded.path, "/v1/documents/hub:memory");
    assert_eq!(recorded.body["markdown"], content);
    assert_eq!(recorded.body["expectedRevision"], 2);
    assert_eq!(
        recorded.authorization.as_deref(),
        Some("Bearer admin-token")
    );

    let (human, _) = ok(
        &[
            "update",
            "doc:space:myrlet:board",
            "--file",
            document_file.to_str().unwrap(),
            "--expected-revision",
            "0",
        ],
        &url,
    )
    .await;
    assert!(human.contains("Document: space:myrlet:board"), "{human}");
    assert!(human.contains("Revision: 1"), "{human}");
}

#[tokio::test]
async fn document_writes_accept_owner_worker_credentials_and_reject_bad_grammar() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let dir = tempfile::tempdir().unwrap();
    let document_file = dir.path().join("memory.md");
    std::fs::write(&document_file, "# Owner write\n").unwrap();

    // Documents are Admin or Owner-tier Worker writable, so a Worker credential is sent.
    let (code, out, err) = run_with_home(
        &[
            "--json",
            "update",
            "doc:hub:memory",
            "--file",
            document_file.to_str().unwrap(),
            "--expected-revision",
            "0",
        ],
        &url,
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let value: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(value["revision"], 1);
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "PUT");
    assert_eq!(recorded.path, "/v1/documents/hub:memory");
    assert_eq!(
        recorded.authorization.as_deref(),
        Some("Bearer worker-bearer")
    );

    let clean = Hub::default();
    let clean_url = start(clean.clone()).await;
    for target in [
        "doc:hub",
        "doc:hub:board",
        "doc:space::board",
        "doc:space:ops:log",
        "doc:space:not valid:memory",
    ] {
        let (code, _, err) = ok_err(&["show", target], &clean_url).await;
        assert_eq!(code, ExitCode::from(2u8), "{target}: {err}");
        assert!(err.contains("Document ID"), "{target}: {err}");
    }
    assert!(
        clean.all().is_empty(),
        "invalid Document IDs are never sent"
    );

    for args in [
        vec!["show", "prompt:hub", "--revisions"],
        vec!["show", "prompt:hub", "--revision", "1"],
        vec!["show", "doc:hub:memory", "--revisions", "--revision", "1"],
        vec!["show", "doc:hub:memory", "--revision", "0"],
        vec![
            "update",
            "doc:hub:memory",
            "--file",
            document_file.to_str().unwrap(),
        ],
        vec![
            "update",
            "doc:space:myrlet:board",
            "--file",
            document_file.to_str().unwrap(),
            "--expected-revision",
            "1",
            "--name",
            "nope",
        ],
    ] {
        let (code, _, err) = ok_err(&args, &clean_url).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
    }
    assert!(clean.all().is_empty(), "rejected grammar sends no request");
}
