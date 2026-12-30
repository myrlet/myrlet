//! Coordinator Document CLI: `show doc:<id>` and `update doc:<id>`.

use crate::support::*;

const DOCUMENT_KEYS: &[&str] = &[
    "id",
    "markdown",
    "revision",
    "spaceId",
    "updatedAtMs",
    "updatedBy",
];
const DOCUMENT_REVISION_KEYS: &[&str] = &["markdown", "revision", "savedAtMs", "updatedBy"];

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
    assert_json_keys(&value, DOCUMENT_KEYS, "show document");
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
    assert_json_keys(&value, &["revisions"], "show document revisions");
    assert_json_keys(
        &value["revisions"][0],
        DOCUMENT_REVISION_KEYS,
        "show document revision",
    );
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
    assert_json_keys(
        &value,
        DOCUMENT_REVISION_KEYS,
        "show retained document revision",
    );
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
    assert_json_keys(&value, DOCUMENT_KEYS, "update document");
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
    assert_json_keys(&value, DOCUMENT_KEYS, "update document with owner worker");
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

#[tokio::test]
async fn document_version_conflict_surfaces_current_revision_without_retry() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let document_file = dir.path().join("board.md");
    let content = "# Stale coordinator write\n";
    std::fs::write(&document_file, content).unwrap();
    let conflict = json!({
        "error": "Conflict",
        "message": "document revision conflict; current revision is 2",
        "revision": 2,
    });

    hub.script_http_error(
        "PUT",
        "/v1/documents/space:myrlet:board",
        409,
        conflict.clone(),
    );
    let (code, out, err) = run(
        &[
            "--json",
            "update",
            "doc:space:myrlet:board",
            "--file",
            document_file.to_str().unwrap(),
            "--expected-revision",
            "1",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(out.is_empty(), "{out}");
    assert_eq!(err.lines().count(), 1, "{err:?}");
    let error: Value = serde_json::from_str(&err).unwrap();
    assert_json_keys(&error, &["error"], "document conflict");
    assert_json_keys(
        &error["error"],
        &["code", "exitCode", "message"],
        "document conflict error",
    );
    assert_eq!(error["error"]["code"], "RuntimeError");
    assert_eq!(error["error"]["exitCode"], 1);
    assert_eq!(
        error["error"]["message"],
        "Hub returned 409 (Conflict): document revision conflict; current revision is 2"
    );

    let requests = hub.all();
    assert_eq!(requests.len(), 1, "a conflict is not retried");
    assert_eq!(requests[0].method, "PUT");
    assert_eq!(requests[0].path, "/v1/documents/space:myrlet:board");
    assert_eq!(
        requests[0].body,
        json!({"markdown": content, "expectedRevision": 1})
    );

    hub.script_http_error("PUT", "/v1/documents/space:myrlet:board", 409, conflict);
    let (code, out, err) = run(
        &[
            "update",
            "doc:space:myrlet:board",
            "--file",
            document_file.to_str().unwrap(),
            "--expected-revision",
            "1",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(out.is_empty(), "{out}");
    assert_eq!(
        err,
        "error: Hub returned 409 (Conflict): document revision conflict; current revision is 2\n"
    );
    assert_eq!(
        hub.all().len(),
        2,
        "a conflict must not trigger a follow-up read or retry"
    );
}
