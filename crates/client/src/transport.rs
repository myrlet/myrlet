//! Concrete native HTTP transport helpers built on `reqwest`.

use std::time::Duration;

use crate::error::ClientError;
use crate::stream::{self, EventStream};

/// Connect bound for every command request; it also bounds establishing the SSE stream.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Fixed command request bound (`storage.md` fixed constants: Request timeout 30 s).
///
/// It covers the request after the connection is established; the long-lived SSE stream has
/// no total bound.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Build a verifying `reqwest` client.
pub(crate) fn client(ca_file: Option<&std::path::Path>) -> Result<reqwest::Client, ClientError> {
    let mut builder = reqwest::Client::builder().connect_timeout(CONNECT_TIMEOUT);
    if let Some(path) = ca_file {
        let pem = std::fs::read(path).map_err(|error| ClientError::Transport(error.to_string()))?;
        let certificates = reqwest::Certificate::from_pem_bundle(&pem).map_err(transport_error)?;
        if certificates.is_empty() {
            return Err(ClientError::Transport("Hub CA bundle is empty".to_owned()));
        }
        for certificate in certificates {
            builder = builder.add_root_certificate(certificate);
        }
    }
    builder.build().map_err(transport_error)
}

/// Send one request; `bearer` and `idempotency_key` are omitted when `None`.
pub(crate) async fn send(
    http: &reqwest::Client,
    method: &str,
    url: &str,
    bearer: Option<&str>,
    idempotency_key: Option<&str>,
    body: Option<Vec<u8>>,
) -> Result<(u16, Vec<u8>), ClientError> {
    let method = method_for(method)?;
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
    let response = request
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(transport_error)?;
    let status = response.status().as_u16();
    let body = response.bytes().await.map_err(transport_error)?.to_vec();
    Ok((status, body))
}

/// Send one request with a caller-supplied `Authorization` value (the `Device` scheme).
pub(crate) async fn send_with_authorization(
    http: &reqwest::Client,
    method: &str,
    url: &str,
    authorization: &str,
    body: Option<Vec<u8>>,
) -> Result<(u16, Vec<u8>), ClientError> {
    let method = method_for(method)?;
    let mut request = http
        .request(method, url)
        .header(reqwest::header::AUTHORIZATION, authorization);
    if let Some(body) = body {
        request = request
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body);
    }
    let response = request
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(transport_error)?;
    let status = response.status().as_u16();
    let body = response.bytes().await.map_err(transport_error)?.to_vec();
    Ok((status, body))
}

fn method_for(method: &str) -> Result<reqwest::Method, ClientError> {
    reqwest::Method::from_bytes(method.as_bytes())
        .map_err(|error| ClientError::Transport(format!("invalid HTTP method: {error}")))
}

/// Open the Hub SSE stream and pump decoded events into a bounded receiver.
///
/// The stream is long-lived and explicitly excluded from the 30 s command request bound
/// (`storage.md` fixed constants), so no per-request `.timeout()` is applied here; the
/// client-level connect bound still covers establishing the connection.
pub(crate) async fn open_sse(
    http: &reqwest::Client,
    url: &str,
    bearer: &str,
    last_event_id: Option<&str>,
) -> Result<EventStream, ClientError> {
    let mut request = http
        .get(url)
        .bearer_auth(bearer)
        .header(reqwest::header::ACCEPT, "text/event-stream");
    if let Some(id) = last_event_id {
        request = request.header("Last-Event-ID", id);
    }
    let response = request.send().await.map_err(transport_error)?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        let body = response.bytes().await.map_err(transport_error)?;
        return Err(ClientError::from_http_response(status, &body));
    }
    Ok(stream::connect(response))
}

fn transport_error(error: reqwest::Error) -> ClientError {
    ClientError::Transport(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::{CONNECT_TIMEOUT, REQUEST_TIMEOUT};

    /// The documented contract is a 10 s connect bound and a 30 s command bound; using the
    /// request bound for connect would let a black-holed connection stall a CLI call 3x
    /// longer than intended.
    #[test]
    fn connect_and_request_timeouts_match_the_documented_bounds() {
        assert_eq!(CONNECT_TIMEOUT.as_secs(), 10);
        assert_eq!(REQUEST_TIMEOUT.as_secs(), 30);
        assert!(CONNECT_TIMEOUT < REQUEST_TIMEOUT);
    }
}
