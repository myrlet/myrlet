#![allow(unused_imports)]

use crate::common::{self, *};

#[tokio::test]
async fn unsupported_methods_return_json_and_advertise_allowed_methods() {
    let hub = start().await;
    let client = reqwest::Client::new();
    for path in ["/v1/health", "/"] {
        let response = client
            .post(format!("{}{path}", hub.base))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 405, "{path}");
        assert_eq!(
            response.headers()["content-type"],
            "application/json",
            "{path}"
        );
        let allow = response.headers()["allow"].to_str().unwrap();
        let methods: Vec<_> = allow.split(',').map(str::trim).collect();
        assert!(
            methods.contains(&"GET") && methods.contains(&"HEAD"),
            "{path}: {allow}"
        );
        let body: serde_json::Value = response.json().await.unwrap();
        assert_eq!(body["error"], "MethodNotAllowed");
        assert!(body["message"]
            .as_str()
            .is_some_and(|message| !message.is_empty()));
    }
    assert_eq!(
        hub.request("POST", "/v1/no-such-route", None, None, None)
            .await
            .0,
        404
    );
}

#[tokio::test]
async fn embedded_ui_never_shadows_the_api_and_respects_the_toggle() {
    let hub = start().await;
    let unknown = hub.get_admin("/v1/does-not-exist").await;
    assert_eq!(unknown.0, 404, "{}", unknown.1);
    assert_eq!(unknown.1["error"], "NotFound");

    let disabled = start_with_ui(false).await;
    for path in ["/", "/tasks/task_1"] {
        let (status, body) = disabled.request("GET", path, None, None, None).await;
        assert_eq!(status, 404, "{path}: {body}");
        assert_eq!(body["error"], "NotFound", "{path}");
    }

    let enabled = start_with_ui(true).await;
    let response = reqwest::Client::new()
        .get(format!("{}/", enabled.base))
        .send()
        .await
        .unwrap();
    // CI builds `apps/web/dist` before Cargo, so the embedded UI always has the app shell.
    assert_eq!(response.status().as_u16(), 200);
    let headers = response.headers();
    let content_type = headers["content-type"].to_str().unwrap();
    assert!(content_type.contains("text/html"), "{content_type}");
    assert_eq!(headers["x-frame-options"], "DENY");
    assert_eq!(headers["x-content-type-options"], "nosniff");
    let policy = headers["content-security-policy"].to_str().unwrap();
    let directives: Vec<_> = policy.split(';').map(str::trim).collect();
    // Artifact previews use an object URL; it is not a script or connection source.
    assert!(directives.contains(&"img-src 'self' data: blob:"));
    assert_eq!(policy.matches("blob:").count(), 1);
    assert!(directives.contains(&"script-src 'self'"));
    assert!(directives.contains(&"connect-src 'self'"));
}
