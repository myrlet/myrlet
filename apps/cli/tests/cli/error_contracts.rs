//! Stable CLI error formatting and exit codes for definitive Hub HTTP failures.

use crate::support::*;

const TASK_ID: &str = "R1DX502S605EFK24";

struct HttpErrorCase {
    status: u16,
    body: Value,
    expected: &'static str,
}

async fn assert_http_error(
    hub: &Hub,
    url: &str,
    args: &[&str],
    method: &str,
    path: &str,
    case: &HttpErrorCase,
) {
    let before = hub.all().len();
    hub.script_http_error(method, path, case.status, case.body.clone());

    let (code, stdout, stderr) = run(args, Some(url), Some("admin-token")).await;
    assert_eq!(code, ExitCode::from(1u8), "{method} {path}: {stderr}");
    assert!(stdout.is_empty(), "{method} {path}: {stdout}");
    assert_eq!(
        stderr.lines().count(),
        1,
        "--json errors must remain one line: {stderr:?}"
    );

    let error: Value = serde_json::from_str(stderr.trim()).expect("stderr is one JSON object");
    assert_eq!(error["error"]["code"], "RuntimeError", "{error}");
    assert_eq!(error["error"]["exitCode"], 1, "{error}");
    assert_eq!(error["error"]["message"], case.expected, "{error}");
    assert!(
        !error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("retry with --idempotency-key"),
        "a definitive 4xx response must not suggest replaying an idempotent write: {error}"
    );

    let requests = hub.all();
    assert_eq!(
        requests.len(),
        before + 1,
        "a definitive 4xx response must be sent exactly once"
    );
    assert_eq!(requests.last().unwrap().method, method);
    assert_eq!(requests.last().unwrap().path, path);
}

#[tokio::test]
async fn task_commands_render_definitive_http_errors_consistently() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let cases = [
        HttpErrorCase {
            status: 401,
            body: json!({
                "error": "Unauthorized",
                "message": "unknown credential",
                "hint": "issue a replacement credential",
            }),
            expected: "Hub rejected the bearer credential: unknown credential\nhint: issue a replacement credential",
        },
        HttpErrorCase {
            status: 403,
            body: json!({
                "error": "Forbidden",
                "message": "the owner or admin tier is required",
                "requiredTier": "owner",
                "currentTier": "worker",
                "hint": "use an owner or admin credential",
            }),
            expected: "Hub returned 403 (Forbidden): the owner or admin tier is required (current tier: worker)\nhint: use an owner or admin credential",
        },
        HttpErrorCase {
            status: 404,
            body: json!({
                "error": "NotFound",
                "message": "no such Task",
                "hint": "check the Task ID and visibility",
            }),
            expected: "Hub returned 404 (NotFound): no such Task\nhint: check the Task ID and visibility",
        },
        HttpErrorCase {
            status: 409,
            body: json!({
                "error": "IdempotencyConflict",
                "message": "Idempotency-Key was reused with a different request",
                "hint": "use a new --idempotency-key",
                "field": "Idempotency-Key",
                "param": "Idempotency-Key",
            }),
            expected: "Hub returned 409 (IdempotencyConflict): Idempotency-Key was reused with a different request\nhint: use a new --idempotency-key\nfield: Idempotency-Key\nparam: Idempotency-Key",
        },
    ];

    for case in &cases {
        assert_http_error(
            &hub,
            &url,
            &["--json", "show", TASK_ID],
            "GET",
            &format!("/v1/tasks/{TASK_ID}"),
            case,
        )
        .await;
        assert_http_error(
            &hub,
            &url,
            &[
                "--json",
                "submit",
                "--title",
                "T",
                "--prompt",
                "P",
                "--idempotency-key",
                "contract-key",
            ],
            "POST",
            "/v1/tasks",
            case,
        )
        .await;
        assert_http_error(
            &hub,
            &url,
            &[
                "--json",
                "append",
                TASK_ID,
                "--message",
                "continue",
                "--request-id",
                "req_http_contract",
            ],
            "POST",
            &format!("/v1/tasks/{TASK_ID}/control"),
            case,
        )
        .await;
    }

    let case = &cases[1];
    hub.script_http_error(
        "GET",
        &format!("/v1/tasks/{TASK_ID}"),
        case.status,
        case.body.clone(),
    );
    let (code, stdout, stderr) = run(&["show", TASK_ID], Some(&url), Some("admin-token")).await;
    assert_eq!(code, ExitCode::from(1u8), "{stderr}");
    assert!(stdout.is_empty(), "{stdout}");
    assert_eq!(stderr, format!("error: {}\n", case.expected));
}

#[tokio::test]
async fn authentication_and_transport_errors_omit_the_bearer_token() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    hub.script_http_error(
        "GET",
        &format!("/v1/tasks/{TASK_ID}"),
        401,
        json!({
            "error": "Unauthorized",
            "message": "unknown credential",
            "hint": "issue a replacement credential",
        }),
    );
    let token = "private-managed-admin-bearer";
    let (code, stdout, stderr) = run(&["--json", "show", TASK_ID], Some(&url), Some(token)).await;
    assert_eq!(code, ExitCode::from(1u8), "{stderr}");
    assert!(stdout.is_empty(), "{stdout}");
    let error: Value = serde_json::from_str(stderr.trim()).expect("stderr is one JSON object");
    assert_eq!(error["error"]["code"], "RuntimeError", "{error}");
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Hub rejected the bearer credential"),
        "{error}"
    );
    assert!(!stderr.contains(token), "{stderr}");
    let requests = hub.all();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].authorization.as_deref(),
        Some(format!("Bearer {token}").as_str())
    );

    // A transport failure must not echo the credential or the target URL.
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = closed.local_addr().unwrap();
    drop(closed);
    let (code, stdout, stderr) = run(
        &["--json", "list", "tasks"],
        Some(&format!("http://{address}")),
        Some(token),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{stderr}");
    assert!(stdout.is_empty(), "{stdout}");
    let error: Value = serde_json::from_str(stderr.trim()).expect("stderr is one JSON object");
    assert_eq!(error["error"]["code"], "RuntimeError", "{error}");
    assert!(!stderr.contains(token), "{stderr}");
    assert!(!stderr.contains(&address.to_string()), "{stderr}");
    assert!(!stderr.contains("http://"), "{stderr}");
}
