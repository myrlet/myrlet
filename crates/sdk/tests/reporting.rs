use protocol::{ClaimNextRequest, TaskId};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use worker_sdk::reporting::{HubReporter, ReportError};
use worker_sdk::tls::build_http_client;

type MockReply = (u16, String);

async fn spawn_mock(replies: Vec<MockReply>) -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock Hub");
    let address = listener.local_addr().expect("mock Hub address");
    let server = tokio::spawn(async move {
        for (status, body) in replies {
            let (mut stream, _) = listener.accept().await.expect("accept request");
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            loop {
                let read = stream.read(&mut buffer).await.expect("read request");
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..read]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            let response = format!(
                "HTTP/1.1 {status} Mock\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream
                .write_all(response.as_bytes())
                .await
                .expect("write response");
            stream.shutdown().await.expect("close response");
        }
    });
    (format!("http://{address}"), server)
}

fn reporter(url: String) -> HubReporter {
    HubReporter::new(
        url,
        "worker-token",
        build_http_client(None).expect("verified HTTP client"),
    )
}

#[tokio::test]
async fn claim_next_treats_empty_pages_as_none_and_rejects_malformed_replies() {
    for (status, body) in [
        (204, String::new()),
        (200, r#"{"claimed":null}"#.to_owned()),
    ] {
        let (url, server) = spawn_mock(vec![(status, body)]).await;
        let claimed = reporter(url)
            .claim_next(Some("conn-1"), &ClaimNextRequest::default())
            .await
            .expect("empty claim-next page");
        assert!(claimed.is_none(), "status {status}");
        server.await.expect("mock server");
    }

    for body in [
        String::new(),
        "not json".to_owned(),
        r#"{"claimed":{"taskId":"ABCDEFGHJKMNPQRS"}}"#.to_owned(),
        r#"{"claimed":[]}"#.to_owned(),
    ] {
        let (url, server) = spawn_mock(vec![(200, body.clone())]).await;
        let error = reporter(url)
            .claim_next(None, &ClaimNextRequest::default())
            .await
            .expect_err("malformed claim-next reply");
        assert!(
            matches!(error, ReportError::Decode(_)),
            "{body:?}: {error:?}"
        );
        assert!(!error.is_retryable());
        server.await.expect("mock server");
    }
}

#[derive(Debug)]
enum Expected {
    Unauthorized,
    StaleWrite,
    Response {
        code: Option<&'static str>,
        field: Option<&'static str>,
    },
}

#[tokio::test]
async fn reporter_http_status_mapping_distinguishes_transient_and_terminal_failures() {
    const TASK_ID: &str = "ABCDEFGHJKMNPQRS";
    let task_id = TaskId::new(TASK_ID).unwrap();
    let cases = [
        (
            429,
            r#"{"error":"TooManyRequests","message":"slow down"}"#,
            true,
            Expected::Response {
                code: Some("TooManyRequests"),
                field: None,
            },
        ),
        (
            503,
            r#"{"error":"ServiceUnavailable","message":"draining"}"#,
            true,
            Expected::Response {
                code: Some("ServiceUnavailable"),
                field: None,
            },
        ),
        (
            400,
            r#"{"error":"InvalidInput","message":"bad limit","field":"limit"}"#,
            false,
            Expected::Response {
                code: Some("InvalidInput"),
                field: Some("limit"),
            },
        ),
        (
            401,
            r#"{"error":"Unauthorized","message":"bad token"}"#,
            false,
            Expected::Unauthorized,
        ),
        (
            403,
            r#"{"error":"Forbidden","message":"owner tier required"}"#,
            false,
            Expected::Unauthorized,
        ),
        (
            404,
            r#"{"error":"NotFound","message":"missing"}"#,
            false,
            Expected::Response {
                code: Some("NotFound"),
                field: None,
            },
        ),
        (
            409,
            r#"{"error":"StaleWrite","message":"superseded"}"#,
            false,
            Expected::StaleWrite,
        ),
        (
            409,
            r#"{"error":"SlotOccupied","message":"slot busy"}"#,
            false,
            Expected::Response {
                code: Some("SlotOccupied"),
                field: None,
            },
        ),
        (
            502,
            "upstream unavailable",
            true,
            Expected::Response {
                code: None,
                field: None,
            },
        ),
    ];

    for (status, body, retryable, expected) in cases {
        let (url, server) = spawn_mock(vec![(status, body.to_owned())]).await;
        let error = reporter(url)
            .get_result(&task_id)
            .await
            .expect_err("HTTP error response");
        assert_eq!(error.is_retryable(), retryable, "status {status}: {error}");
        match expected {
            Expected::Unauthorized => {
                assert!(
                    matches!(&error, ReportError::Unauthorized),
                    "status {status}: {error:?}"
                );
            }
            Expected::StaleWrite => {
                assert!(
                    matches!(&error, ReportError::StaleWrite(id) if id == TASK_ID),
                    "status {status}: {error:?}"
                );
            }
            Expected::Response { code, field } => match &error {
                ReportError::Response {
                    status: actual_status,
                    code: actual_code,
                    field: actual_field,
                    ..
                } => {
                    assert_eq!(*actual_status, status);
                    assert_eq!(actual_code.as_deref(), code);
                    assert_eq!(actual_field.as_deref(), field);
                }
                other => panic!("status {status}: expected a mapped response, got {other:?}"),
            },
        }
        if status == 502 {
            assert!(
                error.to_string().contains("Hub returned HTTP 502"),
                "{error}"
            );
        }
        server.await.expect("mock server");
    }
}
