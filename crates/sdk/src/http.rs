//! Shared Worker HTTP request headers and bounded response reads.

use bytes::Bytes;
use reqwest::{Client, Method, RequestBuilder, StatusCode};

use protocol::CONNECTION_ID_HEADER;

/// Maximum successful JSON reply body read by one Worker request.
const SUCCESS_BODY_LIMIT: usize = 2 * 1024 * 1024;
/// Maximum Hub error body buffered for structured error decoding.
const ERROR_BODY_LIMIT: usize = 16 * 1024;

/// Build an authenticated Worker request with an optional connection token.
pub(crate) fn authenticated(
    http: &Client,
    method: Method,
    url: impl reqwest::IntoUrl,
    bearer: &str,
    connection_id: Option<&str>,
) -> RequestBuilder {
    let request = http.request(method, url).bearer_auth(bearer);
    match connection_id {
        Some(connection_id) => request.header(CONNECTION_ID_HEADER, connection_id),
        None => request,
    }
}

/// Send one request and read a bounded body, using the smaller error budget on non-2xx.
pub(crate) async fn receive(
    request: RequestBuilder,
) -> Result<(StatusCode, Bytes), http_transport::Error> {
    let response = request
        .send()
        .await
        .map_err(http_transport::Error::transport)?;
    let status = response.status();
    let limit = if status.is_success() {
        SUCCESS_BODY_LIMIT
    } else {
        ERROR_BODY_LIMIT
    };
    match http_transport::read_limited(response, limit).await {
        Ok(bytes) => Ok((status, bytes)),
        Err(http_transport::Error::ResponseTooLarge) if !status.is_success() => {
            Ok((status, Bytes::new()))
        }
        Err(error) => Err(error),
    }
}
