//! Concrete native HTTP transport helpers built on the shared `http-transport` policy.

use std::time::Duration;

use http_transport::Error as TransportError;

use crate::error::ClientError;
use crate::stream::{self, EventStream};

/// Connect bound for every command request; it also bounds establishing the SSE stream.
pub const CONNECT_TIMEOUT: Duration = http_transport::CONNECT_TIMEOUT;
/// Fixed command request bound (`storage.md` fixed constants: Request timeout 30 s).
///
/// It covers the request after the connection is established; the long-lived SSE stream has
/// no total bound, but its handshake and streamed download reads are bounded by this value.
pub(crate) const REQUEST_TIMEOUT: Duration = http_transport::REQUEST_TIMEOUT;

/// Build a verifying `reqwest` client under the shared transport policy.
pub(crate) fn client(ca_file: Option<&std::path::Path>) -> Result<reqwest::Client, ClientError> {
    http_transport::build_http_client(ca_file, None)
        .map_err(|error| ClientError::Transport(error.to_string()))
}

/// Send one request; `bearer` and `idempotency_key` are omitted when `None`.
pub(crate) async fn send(
    http: &reqwest::Client,
    method: reqwest::Method,
    url: &str,
    bearer: Option<&str>,
    idempotency_key: Option<&str>,
    body: Option<Vec<u8>>,
) -> Result<bytes::Bytes, ClientError> {
    let mut request = http.request(method, url);
    if let Some(bearer) = bearer {
        request = request.bearer_auth(bearer);
    }
    if let Some(key) = idempotency_key {
        request = request.header("Idempotency-Key", key);
    }
    if let Some(body) = body {
        request = request
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body);
    }
    execute(request, |status| (200..300).contains(&status)).await
}

/// Bound the body before decoding. Error bodies have a smaller budget and a stalled
/// error body on a long-lived SSE or download request still has a deadline.
pub(crate) async fn execute(
    request: reqwest::RequestBuilder,
    success: impl FnOnce(u16) -> bool,
) -> Result<bytes::Bytes, ClientError> {
    let response = http_transport::send_with_total_timeout(request, REQUEST_TIMEOUT)
        .await
        .map_err(map_error)?;
    if !success(response.status().as_u16()) {
        return Err(http_error(response).await);
    }
    http_transport::read_limited(response, 32 * 1024 * 1024)
        .await
        .map_err(map_error)
}

pub(crate) async fn http_error(response: reqwest::Response) -> ClientError {
    let status = response.status().as_u16();
    let body = tokio::time::timeout(
        REQUEST_TIMEOUT,
        http_transport::read_limited(response, 16 * 1024),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .unwrap_or_default();
    ClientError::from_http_response(status, &body)
}

/// Map the shared transport classification onto the client's public error surface.
pub(crate) fn map_error(error: TransportError) -> ClientError {
    match error {
        TransportError::Transport(message) => ClientError::Transport(message),
        other => ClientError::Decode(other.to_string()),
    }
}

/// Open the Hub SSE stream and pump decoded events into a bounded receiver.
///
/// The stream is long-lived and explicitly excluded from the 30 s total command request
/// bound (`storage.md` fixed constants), so only the handshake/header phase is bounded here;
/// the client-level connect bound still covers establishing the connection.
pub(crate) async fn open_sse(
    http: &reqwest::Client,
    url: &str,
    bearer: &str,
) -> Result<EventStream, ClientError> {
    open_sse_with_timeout(http, url, bearer, REQUEST_TIMEOUT).await
}

async fn open_sse_with_timeout(
    http: &reqwest::Client,
    url: &str,
    bearer: &str,
    timeout: Duration,
) -> Result<EventStream, ClientError> {
    let request = http
        .get(url)
        .bearer_auth(bearer)
        .header(reqwest::header::ACCEPT, "text/event-stream");
    let response = http_transport::send_with_header_timeout(request, timeout)
        .await
        .map_err(map_error)?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(http_error(response).await);
    }
    Ok(stream::connect(response))
}

#[cfg(test)]
mod tests {
    use super::{open_sse_with_timeout, CONNECT_TIMEOUT, REQUEST_TIMEOUT};
    use crate::error::ClientError;
    use std::time::{Duration, Instant};

    /// The documented contract is a 10 s connect bound and a 30 s command bound; using the
    /// request bound for connect would let a black-holed connection stall a CLI call 3x
    /// longer than intended.
    #[test]
    fn connect_and_request_timeouts_match_the_documented_bounds() {
        assert_eq!(CONNECT_TIMEOUT.as_secs(), 10);
        assert_eq!(REQUEST_TIMEOUT.as_secs(), 30);
        assert!(CONNECT_TIMEOUT < REQUEST_TIMEOUT);
    }

    #[tokio::test]
    async fn sse_handshake_is_bounded_without_a_total_stream_timeout() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(1)).await;
        });
        let http = super::client(None).unwrap();
        let started = Instant::now();
        let error = open_sse_with_timeout(
            &http,
            &format!("http://{address}/v1/events"),
            "secret-token",
            Duration::from_millis(50),
        )
        .await
        .err()
        .expect("the server never sends response headers");
        assert!(matches!(error, ClientError::Transport(_)), "{error:?}");
        assert!(!error.to_string().contains(&address.to_string()), "{error}");
        assert!(started.elapsed() < Duration::from_millis(500));
        server.abort();
    }
}
