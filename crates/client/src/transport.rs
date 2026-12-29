//! Concrete native HTTP transport helpers built on the shared `http-transport` policy.

use std::time::Duration;

use http_transport::Error as TransportError;
use tokio::io::AsyncWriteExt;

use crate::error::ClientError;
use crate::stream::{self, EventStream};

/// Connect bound for every command request; it also bounds establishing the SSE stream.
pub const CONNECT_TIMEOUT: Duration = http_transport::CONNECT_TIMEOUT;
/// Fixed command request bound (`storage.md` fixed constants: Request timeout 30 s).
///
/// It covers the request after the connection is established; the long-lived SSE stream has
/// no total bound, but its handshake and streamed download reads are bounded by this value.
pub(crate) const REQUEST_TIMEOUT: Duration = http_transport::REQUEST_TIMEOUT;

/// Maximum JSON document read by one unauthenticated public probe.
const PUBLIC_PROBE_BODY_LIMIT: usize = 64 * 1024;
/// Maximum successful response body buffered by an ordinary authenticated request.
const RESPONSE_BODY_LIMIT: usize = 32 * 1024 * 1024;
/// Maximum Hub error body buffered for structured error decoding.
const ERROR_BODY_LIMIT: usize = 16 * 1024;

/// One unauthenticated GET observation that preserves non-2xx status codes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicProbe {
    pub status: u16,
    pub body: Vec<u8>,
}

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
    read_success_body(response, success, RESPONSE_BODY_LIMIT).await
}

/// Buffer one response body when `success` accepts its status, otherwise decode its error.
async fn read_success_body(
    response: reqwest::Response,
    success: impl FnOnce(u16) -> bool,
    limit: usize,
) -> Result<bytes::Bytes, ClientError> {
    if !success(response.status().as_u16()) {
        return Err(http_error(response).await);
    }
    http_transport::read_limited(response, limit)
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
    let body = read_success_body(response, success, RESPONSE_BODY_LIMIT).await?;
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    Ok(ProbeResponse {
        latency_ms,
        server_time_ms,
        body,
    })
}

/// Send one unauthenticated GET, preserving its status and a bounded 2xx body.
pub(crate) async fn public_probe(
    http: &reqwest::Client,
    url: &str,
    timeout: Duration,
) -> Result<PublicProbe, ClientError> {
    let response = http_transport::send_with_total_timeout(http.get(url), timeout)
        .await
        .map_err(map_error)?;
    let status = response.status().as_u16();
    let body = if (200..300).contains(&status) {
        http_transport::read_limited(response, PUBLIC_PROBE_BODY_LIMIT)
            .await
            .map_err(map_error)?
            .to_vec()
    } else {
        Vec::new()
    };
    Ok(PublicProbe { status, body })
}

/// Parse one IMF-fixdate `Date` response header (`Sun, 06 Nov 1994 08:49:37 GMT`) into
/// Unix milliseconds. Returns `None` for any other shape, invalid weekday, or unsafe year.
pub(crate) fn parse_http_date_ms(raw: &str) -> Option<i64> {
    const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let (weekday, rest) = raw.trim().split_once(", ")?;
    let weekday_index = WEEKDAYS.iter().position(|name| *name == weekday)? as i64;
    let rest = rest.as_bytes();
    if rest.len() != 24 {
        return None;
    }
    let day = parse_fixed_digits(&rest[0..2], 2)?;
    if rest[2] != b' ' {
        return None;
    }
    let month = match &rest[3..6] {
        b"Jan" => 1,
        b"Feb" => 2,
        b"Mar" => 3,
        b"Apr" => 4,
        b"May" => 5,
        b"Jun" => 6,
        b"Jul" => 7,
        b"Aug" => 8,
        b"Sep" => 9,
        b"Oct" => 10,
        b"Nov" => 11,
        b"Dec" => 12,
        _ => return None,
    };
    if rest[6] != b' ' {
        return None;
    }
    let year = parse_fixed_digits(&rest[7..11], 4)?;
    if !(1970..=9999).contains(&year) || rest[11] != b' ' {
        return None;
    }
    let hour = parse_fixed_digits(&rest[12..14], 2)?;
    if rest[14] != b':' {
        return None;
    }
    let minute = parse_fixed_digits(&rest[15..17], 2)?;
    if rest[17] != b':' {
        return None;
    }
    let second = parse_fixed_digits(&rest[18..20], 2)?;
    if &rest[20..24] != b" GMT".as_slice() {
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
    let days = days_since_epoch(year, month, day)?;
    // Unix epoch 1970-01-01 was Thursday (index 3 when Monday is 0).
    if (3 + days).rem_euclid(7) != weekday_index {
        return None;
    }
    let seconds = days
        .checked_mul(86_400)?
        .checked_add(hour * 3_600 + minute * 60 + second)?;
    seconds.checked_mul(1_000)
}

fn parse_fixed_digits(raw: &[u8], digits: usize) -> Option<i64> {
    if raw.len() != digits {
        return None;
    }
    let mut value = 0i64;
    for &byte in raw {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value.checked_mul(10)?.checked_add(i64::from(byte - b'0'))?;
    }
    Some(value)
}

/// Days from the Unix epoch to one proleptic Gregorian civil date.
fn days_since_epoch(year: i64, month: i64, day: i64) -> Option<i64> {
    let adjusted_year = if month <= 2 {
        year.checked_sub(1)?
    } else {
        year
    };
    let era = if adjusted_year >= 0 {
        adjusted_year
    } else {
        adjusted_year.checked_sub(399)?
    } / 400;
    let year_of_era = adjusted_year.checked_sub(era.checked_mul(400)?)?;
    let month_prime = (month + 9) % 12;
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era
        .checked_mul(365)?
        .checked_add(year_of_era / 4)?
        .checked_sub(year_of_era / 100)?
        .checked_add(day_of_year)?;
    era.checked_mul(146_097)?
        .checked_add(day_of_era)?
        .checked_sub(719_468)
}

pub(crate) async fn http_error(response: reqwest::Response) -> ClientError {
    let status = response.status().as_u16();
    let body = tokio::time::timeout(
        REQUEST_TIMEOUT,
        http_transport::read_limited(response, ERROR_BODY_LIMIT),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .unwrap_or_default();
    ClientError::from_http_response(status, &body)
}

/// Send one authenticated streaming GET and require a `2xx` response before returning it.
pub(crate) async fn open_streaming_get(
    http: &reqwest::Client,
    url: &str,
    bearer: &str,
    accept: Option<&str>,
    timeout: Duration,
) -> Result<reqwest::Response, ClientError> {
    let mut request = http.get(url).bearer_auth(bearer);
    if let Some(accept) = accept {
        request = request.header(reqwest::header::ACCEPT, accept);
    }
    let response = http_transport::send_with_header_timeout(request, timeout)
        .await
        .map_err(map_error)?;
    if !(200..300).contains(&response.status().as_u16()) {
        return Err(http_error(response).await);
    }
    Ok(response)
}

/// Stream a bounded response body into `writer`, mapping local write failures separately.
pub(crate) async fn copy_body<W>(
    mut response: reqwest::Response,
    writer: &mut W,
    timeout: Duration,
    limit: u64,
    too_large: &str,
) -> Result<u64, ClientError>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    let mut written = 0_u64;
    while let Some(chunk) = http_transport::next_chunk(&mut response, timeout)
        .await
        .map_err(map_error)?
    {
        let next = written.saturating_add(chunk.len() as u64);
        if next > limit {
            return Err(ClientError::Decode(too_large.to_owned()));
        }
        writer
            .write_all(&chunk)
            .await
            .map_err(|error| ClientError::Write(error.to_string()))?;
        written = next;
    }
    writer
        .flush()
        .await
        .map_err(|error| ClientError::Write(error.to_string()))?;
    Ok(written)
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
    let response =
        open_streaming_get(http, url, bearer, Some("text/event-stream"), timeout).await?;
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
            "Fri, 19 Dec 2026 14:28:17 GMT",
            "sat, 19 Dec 2026 14:28:17 GMT",
            "Sat, 9 Dec 2026 14:28:17 GMT",
            "Sat, 19 Dec 2026 4:28:17 GMT",
            "Sat, 19 Dec 20260 14:28:17 GMT",
            "Sat, 19 Dec 1969 00:00:00 GMT",
            "Sat, 19 Dec 999999999999999999999 14:28:17 GMT",
            "Sat, 19 Dec 2026 14:28:17 GMT extra",
            "Thu,  01 Jan 1970 00:00:00 GMT",
            "Thu, 01 Jan 1970 00:00:00  GMT",
            "Thu, 01 Jan 1970 00:00:00\tGMT",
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
