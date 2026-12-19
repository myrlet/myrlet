//! Read-only full-text search CLI: request shape, rendering, and grammar validation.

use crate::support::*;

#[tokio::test]
async fn search_sends_filters_and_renders_results() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (human, _) = ok(&["search", "nebula"], &url).await;
    assert!(human.contains("task  R1DX502S605EFK24"), "{human}");
    assert!(human.contains("space=general"), "{human}");
    assert!(human.contains("<mark>nebula</mark> task title"), "{human}");
    assert!(
        human.contains("doc  hub:memory  space=-  time=200"),
        "{human}"
    );
    let request = hub.all().pop().unwrap();
    assert_eq!(request.method, "GET");
    assert_eq!(request.path, "/v1/search?q=nebula");
    assert_eq!(request.authorization.as_deref(), Some("Bearer admin-token"));

    let (json, _) = ok(
        &[
            "--json",
            "search",
            "nebula launch",
            "--space",
            "general",
            "--kind",
            "task",
            "--limit",
            "5",
        ],
        &url,
    )
    .await;
    let value: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["results"][0]["kind"], "task");
    assert_eq!(value["results"][0]["id"], "R1DX502S605EFK24");
    assert_eq!(value["results"][0]["spaceId"], "general");
    assert_eq!(
        value["results"][0]["snippet"],
        "<mark>nebula</mark> task title"
    );
    assert_eq!(value["results"][0]["timestampMs"], 100);
    assert!(value["results"][1]["spaceId"].is_null());
    let request = hub.all().pop().unwrap();
    assert_eq!(
        request.path,
        "/v1/search?q=nebula+launch&spaceId=general&kind=task&limit=5"
    );
}

#[tokio::test]
async fn search_grammar_errors_are_usage_errors() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    for argv in [
        vec!["search"],
        vec!["search", "   "],
        vec!["search", "nebula", "--kind", "user"],
        vec!["search", "nebula", "--limit", "0"],
        vec!["search", "nebula", "--limit", "101"],
        vec!["search", "nebula", "--space", "bad space"],
    ] {
        let (code, out, err) = ok_err(&argv, &url).await;
        assert_eq!(code, ExitCode::from(2u8), "{argv:?}: {err}");
        assert!(out.is_empty(), "{argv:?}: {out}");
    }
    assert!(hub.all().is_empty(), "usage errors never reach the Hub");
}
