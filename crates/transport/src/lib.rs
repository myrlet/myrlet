//! Thin native HTTP/TLS transport policy shared by `client` and `worker-sdk`.
//!
//! This crate owns verified TLS, refusal of environment proxies and redirects, the
//! fixed connect/request timeouts, bounded response reads, and sanitized transport
//! error classification. It carries no Hub DTOs or protocol behavior.

use std::time::Duration;

use bytes::{Bytes, BytesMut};
use reqwest::Response;

mod tls;

pub use tls::{
    build_http_client, build_http_client_pinned, build_http_client_pinned_addrs, build_tls_config,
    TlsConfigError,
};

/// Connect bound for every Hub request, including establishing an SSE stream.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Fixed command request bound (`storage.md` fixed constants: Request timeout 30 s).
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

const TIMEOUT_MESSAGE: &str = "operation timed out";

/// Classification of a failed HTTP exchange before a caller maps it onto its public surface.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Transport(String),
    #[error("Hub reply exceeds the response limit")]
    ResponseTooLarge,
}

impl Error {
    /// Classify a `reqwest` failure while removing the request URL from its message.
    pub fn transport(error: reqwest::Error) -> Self {
        Self::Transport(transport_message(error))
    }
}

/// Sanitize one `reqwest` failure for display: never echo the request URL.
pub fn transport_message(error: reqwest::Error) -> String {
    error.without_url().to_string()
}

/// Send a command request with a total request timeout (including body reading).
pub async fn send_with_total_timeout(
    request: reqwest::RequestBuilder,
    timeout: Duration,
) -> Result<Response, Error> {
    request
        .timeout(timeout)
        .send()
        .await
        .map_err(Error::transport)
}

/// Send a streaming request with a bound on connecting and receiving response headers.
///
/// The returned response remains suitable for a long-lived body: no total timeout is applied.
pub async fn send_with_header_timeout(
    request: reqwest::RequestBuilder,
    timeout: Duration,
) -> Result<Response, Error> {
    match tokio::time::timeout(timeout, request.send()).await {
        Ok(Ok(response)) => Ok(response),
        Ok(Err(error)) => Err(Error::transport(error)),
        Err(_) => Err(Error::Transport(TIMEOUT_MESSAGE.to_owned())),
    }
}

/// Read one response chunk with an idle timeout that resets after each received chunk.
pub async fn next_chunk(
    response: &mut Response,
    timeout: Duration,
) -> Result<Option<Bytes>, Error> {
    match tokio::time::timeout(timeout, response.chunk()).await {
        Ok(Ok(chunk)) => Ok(chunk),
        Ok(Err(error)) => Err(Error::transport(error)),
        Err(_) => Err(Error::Transport(TIMEOUT_MESSAGE.to_owned())),
    }
}

/// How many consecutive empty chunks are tolerated before the read is treated as a stall.
const EMPTY_CHUNK_LIMIT: usize = 64;

/// Buffer a response body up to `limit` bytes; crossing the limit is a decode failure.
///
/// Each chunk has an idle bound of [`REQUEST_TIMEOUT`], and a run of empty chunks is
/// rejected. A peer that dribbles empty frames or stops mid-body cannot hold the caller
/// open after the response headers have already arrived.
pub async fn read_limited(response: Response, limit: usize) -> Result<Bytes, Error> {
    read_limited_with_idle(response, limit, REQUEST_TIMEOUT).await
}

async fn read_limited_with_idle(
    mut response: Response,
    limit: usize,
    idle: Duration,
) -> Result<Bytes, Error> {
    let mut body = BytesMut::new();
    let mut empty_chunks = 0usize;
    loop {
        let chunk = match tokio::time::timeout(idle, response.chunk()).await {
            Ok(Ok(chunk)) => chunk,
            Ok(Err(error)) => return Err(Error::transport(error)),
            Err(_) => return Err(Error::Transport(TIMEOUT_MESSAGE.to_owned())),
        };
        let Some(chunk) = chunk else {
            return Ok(body.freeze());
        };
        if chunk.is_empty() {
            empty_chunks = empty_chunks.saturating_add(1);
            if empty_chunks > EMPTY_CHUNK_LIMIT {
                return Err(Error::Transport(
                    "Hub reply stalled on empty body chunks".to_owned(),
                ));
            }
            continue;
        }
        empty_chunks = 0;
        if chunk.len() > limit.saturating_sub(body.len()) {
            return Err(Error::ResponseTooLarge);
        }
        body.extend_from_slice(&chunk);
    }
}

/// The shared transient HTTP status set. Callers may add their own additional retry statuses.
pub fn is_retryable_status(status: u16) -> bool {
    matches!(status, 408 | 429 | 502 | 503 | 504)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn header_timeout_bounds_a_stalled_response() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(1)).await;
        });
        let http = build_http_client(None, None).unwrap();
        let started = Instant::now();
        let error = send_with_header_timeout(
            http.get(format!("http://{address}/stalled")),
            Duration::from_millis(50),
        )
        .await
        .expect_err("headers never arrive");
        assert!(matches!(error, Error::Transport(_)), "{error:?}");
        assert!(started.elapsed() < Duration::from_millis(500));
        server.abort();
    }

    #[tokio::test]
    async fn total_request_deadline_covers_the_body_after_headers_and_redacts_the_url() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 512];
            let _ = stream.read(&mut request).await;
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
            stream.flush().await.unwrap();
            std::future::pending::<()>().await;
        });
        let http = build_http_client(None, None).unwrap();
        let mut response = send_with_total_timeout(
            http.get(format!(
                "http://{address}/private-path?token=private-marker"
            )),
            Duration::from_millis(200),
        )
        .await
        .expect("response headers arrive before the total deadline");
        let error = tokio::time::timeout(
            Duration::from_secs(1),
            next_chunk(&mut response, Duration::from_secs(2)),
        )
        .await
        .expect("the total deadline must not reset after extracting the response")
        .expect_err("the body stalls before the total deadline");
        assert!(matches!(error, Error::Transport(_)), "{error:?}");
        let message = error.to_string();
        assert!(!message.contains(&address.to_string()), "{message}");
        assert!(!message.contains("private-marker"), "{message}");
        server.abort();
    }

    #[tokio::test]
    async fn idle_timeout_bounds_a_stalled_download() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 512];
            let _ = stream.read(&mut request).await;
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nhello",
                )
                .await
                .unwrap();
            stream.flush().await.unwrap();
            tokio::time::sleep(Duration::from_secs(1)).await;
        });
        let http = build_http_client(None, None).unwrap();
        let mut response = send_with_header_timeout(
            http.get(format!("http://{address}/download")),
            Duration::from_millis(500),
        )
        .await
        .unwrap();
        let first = next_chunk(&mut response, Duration::from_millis(500))
            .await
            .unwrap()
            .expect("first body bytes");
        assert_eq!(&first[..], b"hello");
        let started = Instant::now();
        let error = next_chunk(&mut response, Duration::from_millis(50))
            .await
            .expect_err("the rest of the body stalls");
        assert!(matches!(error, Error::Transport(_)), "{error:?}");
        assert!(started.elapsed() < Duration::from_millis(500));
        server.abort();
    }

    #[tokio::test]
    async fn bounded_reads_accept_the_limit_and_reject_an_oversized_body() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = [0_u8; 512];
                let _ = stream.read(&mut request).await;
                let _ = stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
                    )
                    .await;
            }
        });
        let http = build_http_client(None, None).unwrap();
        let response = send_with_total_timeout(
            http.get(format!("http://{address}/one")),
            Duration::from_secs(1),
        )
        .await
        .unwrap();
        assert_eq!(&read_limited(response, 5).await.unwrap()[..], b"hello");

        let response = send_with_total_timeout(
            http.get(format!("http://{address}/two")),
            Duration::from_secs(1),
        )
        .await
        .unwrap();
        assert_eq!(
            read_limited(response, 4).await.unwrap_err(),
            Error::ResponseTooLarge
        );
        server.abort();
    }

    #[test]
    fn transport_error_messages_never_echo_the_request_url() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let http = build_http_client(None, None).unwrap();
            let error = send_with_total_timeout(
                http.get(format!("http://{address}/secret-path?token=secret")),
                Duration::from_secs(1),
            )
            .await
            .unwrap_err();
            let message = error.to_string();
            assert!(!message.contains("secret"), "{message}");
            assert!(!message.contains(&address.to_string()), "{message}");
        });
    }

    #[tokio::test]
    async fn chunked_bodies_stop_at_the_limit_across_chunks() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = [0_u8; 512];
                let _ = stream.read(&mut request).await;
                let _ = stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n\
3\r\nhel\r\n3\r\nlo!\r\n0\r\n\r\n",
                    )
                    .await;
            }
        });
        let http = build_http_client(None, None).unwrap();
        let response = send_with_header_timeout(
            http.get(format!("http://{address}/full")),
            Duration::from_secs(1),
        )
        .await
        .unwrap();
        assert_eq!(&read_limited(response, 6).await.unwrap()[..], b"hello!");
        let response = send_with_header_timeout(
            http.get(format!("http://{address}/short")),
            Duration::from_secs(1),
        )
        .await
        .unwrap();
        assert_eq!(
            read_limited(response, 4).await.unwrap_err(),
            Error::ResponseTooLarge
        );
        server.abort();
    }

    #[tokio::test]
    async fn a_stalled_body_cannot_hold_read_limited_open() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 512];
            let _ = stream.read(&mut request).await;
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello")
                .await
                .unwrap();
            stream.flush().await.unwrap();
            tokio::time::sleep(Duration::from_secs(2)).await;
        });
        let http = build_http_client(None, None).unwrap();
        let response = send_with_header_timeout(
            http.get(format!("http://{address}/stall")),
            Duration::from_secs(1),
        )
        .await
        .unwrap();
        let started = Instant::now();
        let error = read_limited_with_idle(response, 64, Duration::from_millis(50))
            .await
            .expect_err("the body never finishes");
        assert!(matches!(error, Error::Transport(_)), "{error:?}");
        assert!(started.elapsed() < Duration::from_millis(500));
        server.abort();
    }

    #[tokio::test]
    async fn redirects_are_refused_instead_of_followed() {
        let secret = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let secret_addr = secret.local_addr().unwrap();
        let redirect = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let redirect_addr = redirect.local_addr().unwrap();
        let secret_task = tokio::spawn(async move {
            let (mut stream, _) = secret.accept().await.unwrap();
            let mut request = [0_u8; 512];
            let _ = stream.read(&mut request).await;
            let _ = stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\nfollowed",
                )
                .await;
        });
        let redirect_task = tokio::spawn(async move {
            let (mut stream, _) = redirect.accept().await.unwrap();
            let mut request = [0_u8; 1024];
            let _ = stream.read(&mut request).await;
            let body = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://{secret_addr}/followed-secret\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.write_all(body.as_bytes()).await;
        });
        let http = build_http_client(None, None).unwrap();
        let response = send_with_header_timeout(
            http.get(format!("http://{redirect_addr}/start")),
            Duration::from_secs(1),
        )
        .await
        .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::FOUND);
        let body = read_limited(response, 64).await.unwrap();
        assert!(
            body.is_empty(),
            "redirect body must not be the followed target"
        );
        secret_task.abort();
        redirect_task.abort();
    }

    #[test]
    fn the_shared_retryable_status_set_is_exact() {
        for status in 100..=599 {
            assert_eq!(
                is_retryable_status(status),
                matches!(status, 408 | 429 | 502 | 503 | 504),
                "{status}"
            );
        }
    }
}
