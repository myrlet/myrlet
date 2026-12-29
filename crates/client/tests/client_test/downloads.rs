use super::*;

/// A sink that rejects every write, modelling a full or unwritable output file.
struct FailingWriter;

impl tokio::io::AsyncWrite for FailingWriter {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
        _buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::task::Poll::Ready(Err(std::io::Error::other("disk full")))
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn a_download_writer_failure_is_local_not_transport() {
    let app = Router::new().route(
        "/v1/tasks/:task_id/deliverable/artifacts/:artifact_id",
        get(|| async { b"payload".to_vec() }),
    );
    let client = admin_client(app).await;

    let error = client
        .download_artifact(
            &TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            "art_1",
            &mut FailingWriter,
        )
        .await
        .expect_err("the sink rejects the bytes");

    assert!(matches!(error, ClientError::Write(_)), "{error:?}");
    assert!(
        !error.is_retryable(),
        "a local sink failure must not be retried as a transport blip"
    );
}

#[tokio::test]
async fn task_archive_download_streams_bytes_and_returns_the_response_metadata() {
    let body = b"raw stdout\n\xff".to_vec();
    let sha256 = protocol::sha256_hex(&body);
    let task_id = TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    let seen = SeenPaths::default();
    let response_body = body.clone();
    let response_sha256 = sha256.clone();
    let app = Router::new()
        .route(
            "/v1/tasks/:id/archive",
            get(
                move |State(seen): State<SeenPaths>, headers: HeaderMap, uri: axum::http::Uri| {
                    let body = response_body.clone();
                    let sha256 = response_sha256.clone();
                    async move {
                        let auth = headers
                            .get("authorization")
                            .and_then(|value| value.to_str().ok())
                            .map(str::to_owned);
                        seen.0
                            .lock()
                            .unwrap()
                            .push(("GET".to_string(), uri.to_string(), auth));
                        let mut response = Response::new(Body::from(body.clone()));
                        let headers = response.headers_mut();
                        headers.insert(
                            axum::http::header::CONTENT_LENGTH,
                            axum::http::HeaderValue::from_str(&body.len().to_string()).unwrap(),
                        );
                        headers.insert(
                            axum::http::header::ETAG,
                            axum::http::HeaderValue::from_str(&format!("\"{sha256}\"")).unwrap(),
                        );
                        response
                    }
                },
            ),
        )
        .with_state(seen.clone());
    let client = admin_client(app).await;

    let mut output = Vec::new();
    let metadata = client
        .download_task_archive(&task_id, &mut output)
        .await
        .unwrap();
    assert_eq!(metadata.raw_length, body.len() as u64);
    assert_eq!(metadata.raw_sha256, sha256);
    assert_eq!(output, body);
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(recorded.0, "GET");
    assert_eq!(recorded.1, format!("/v1/tasks/{task_id}/archive"));
    assert_eq!(recorded.2.as_deref(), Some("Bearer admin-token"));
}

#[tokio::test]
async fn task_archive_download_requires_bounded_length_and_sha256_etag() {
    let valid_sha256 = protocol::sha256_hex(b"raw");
    let app = Router::new().route(
        "/v1/tasks/:id/archive",
        get(
            |axum::extract::Path(id): axum::extract::Path<String>| async move {
                match id.as_str() {
                    "AAAAAAAAAAAAAAAA" => Response::builder()
                        .status(StatusCode::OK)
                        .header(axum::http::header::ETAG, format!("\"{valid_sha256}\""))
                        .body(Body::from_stream(futures::stream::once(async {
                            Ok::<_, std::io::Error>(b"raw".to_vec())
                        })))
                        .unwrap(),
                    "BBBBBBBBBBBBBBBB" => Response::builder()
                        .status(StatusCode::OK)
                        .header(axum::http::header::ETAG, "\"not-a-sha256\"")
                        .body(Body::from("raw"))
                        .unwrap(),
                    "CCCCCCCCCCCCCCCC" => Response::builder()
                        .status(StatusCode::OK)
                        .header(
                            axum::http::header::CONTENT_LENGTH,
                            (protocol::MAX_ARCHIVE_UNCOMPRESSED_BYTES + 1).to_string(),
                        )
                        .header(axum::http::header::ETAG, format!("\"{valid_sha256}\""))
                        .body(Body::from_stream(futures::stream::pending::<
                            Result<Vec<u8>, std::io::Error>,
                        >()))
                        .unwrap(),
                    _ => StatusCode::NOT_FOUND.into_response(),
                }
            },
        ),
    );
    let client = admin_client(app).await;

    for (id, needle) in [
        ("AAAAAAAAAAAAAAAA", "Content-Length"),
        ("BBBBBBBBBBBBBBBB", "ETag"),
        ("CCCCCCCCCCCCCCCC", "maximum size"),
    ] {
        let mut output = Vec::new();
        let error = client
            .download_task_archive(&TaskId::new(id).unwrap(), &mut output)
            .await
            .unwrap_err();
        assert!(matches!(error, ClientError::Decode(_)), "{id}: {error:?}");
        assert!(error.to_string().contains(needle), "{id}: {error}");
        assert!(!error.is_retryable());
    }
}

#[tokio::test]
async fn task_archive_download_writer_failure_is_local_not_transport() {
    let body = b"payload".to_vec();
    let sha256 = protocol::sha256_hex(&body);
    let response_body = body.clone();
    let app = Router::new().route(
        "/v1/tasks/:id/archive",
        get(move || {
            let body = response_body.clone();
            let sha256 = sha256.clone();
            async move {
                Response::builder()
                    .status(StatusCode::OK)
                    .header(axum::http::header::CONTENT_LENGTH, body.len().to_string())
                    .header(axum::http::header::ETAG, format!("\"{sha256}\""))
                    .body(Body::from(body))
                    .unwrap()
            }
        }),
    );
    let client = admin_client(app).await;
    let error = client
        .download_task_archive(
            &TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            &mut FailingWriter,
        )
        .await
        .expect_err("the sink rejects the bytes");
    assert!(matches!(error, ClientError::Write(_)), "{error:?}");
    assert!(!error.is_retryable());
}
