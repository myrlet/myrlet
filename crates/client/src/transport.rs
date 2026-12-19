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

/// One timed unauthenticated probe response: the body, the end-to-end latency, and the
/// Hub's `Date` header parsed to Unix milliseconds when the server sent one.
pub(crate) struct ProbeResponse {
    pub(crate) latency_ms: u64,
    pub(crate) server_time_ms: Option<i64>,
    pub(crate) body: bytes::Bytes,
}

/// Send one unauthenticated GET and measure its round-trip latency.
pub(crate) async fn probe(
    http: &reqwest::Client,
    url: &str,
    success: impl FnOnce(u16) -> bool,
) -> Result<ProbeResponse, ClientError> {
    let started = std::time::Instant::now();
    let response = http_transport::send_with_total_timeout(http.get(url), REQUEST_TIMEOUT)
        .await
        .map_err(map_error)?;
    let server_time_ms = response
        .headers()
        .get(reqwest::header::DATE)
        .and_then(|value| value.to_str().ok())
        .and_then(parse_http_date_ms);
    if !success(response.status().as_u16()) {
        return Err(http_error(response).await);
    }
    let body = http_transport::read_limited(response, 32 * 1024 * 1024)
        .await
        .map_err(map_error)?;
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    Ok(ProbeResponse {
        latency_ms,
        server_time_ms,
        body,
    })
}

/// Parse one IMF-fixdate `Date` response header (`Sun, 06 Nov 1994 08:49:37 GMT`) into
/// Unix milliseconds. Returns `None` for any other shape.
pub(crate) fn parse_http_date_ms(raw: &str) -> Option<i64> {
    let (_, rest) = raw.trim().split_once(", ")?;
    let mut parts = rest.split_ascii_whitespace();
    let day: i64 = parts.next()?.parse().ok()?;
    let month = match parts.next()? {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let year: i64 = parts.next()?.parse().ok()?;
    let mut time = parts.next()?.split(':');
    let hour: i64 = time.next()?.parse().ok()?;
    let minute: i64 = time.next()?.parse().ok()?;
    let second: i64 = time.next()?.parse().ok()?;
    if time.next().is_some() || parts.next()? != "GMT" || parts.next().is_some() {
        return None;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if !(1..=days_in_month).contains(&day) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let seconds = days_since_epoch(year, month, day)
        .checked_mul(86_400)?
        .checked_add(hour * 3_600 + minute * 60 + second)?;
    seconds.checked_mul(1_000)
}

/// Days from the Unix epoch to one proleptic Gregorian civil date.
fn days_since_epoch(year: i64, month: i64, day: i64) -> i64 {
    let adjusted_year = if month <= 2 { year - 1 } else { year };
    let era = if adjusted_year >= 0 {
        adjusted_year
    } else {
        adjusted_year - 399
    } / 400;
    let year_of_era = adjusted_year - era * 400;
    let month_prime = (month + 9) % 12;
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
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
    use super::{open_sse_with_timeout, parse_http_date_ms, CONNECT_TIMEOUT, REQUEST_TIMEOUT};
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

    #[test]
    fn imf_fixdate_parses_to_unix_milliseconds() {
        assert_eq!(parse_http_date_ms("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
        assert_eq!(
            parse_http_date_ms("Sun, 06 Nov 1994 08:49:37 GMT"),
            Some(784_111_777_000)
        );
        assert_eq!(
            parse_http_date_ms("Sat, 19 Dec 2026 14:28:17 GMT"),
            Some(1_797_690_497_000)
        );
        for invalid in [
            "",
            "Sat, 19 Dec 2026 14:28:17 UTC",
            "Sat, 31 Feb 2026 14:28:17 GMT",
            "Sat, 19 Dec 2026 24:00:00 GMT",
            "Sat, 19 Dec 2026 14:28 GMT",
            "19 Dec 2026 14:28:17 GMT",
        ] {
            assert_eq!(parse_http_date_ms(invalid), None, "{invalid:?}");
        }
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
