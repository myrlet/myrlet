//! Callback URL validation, public-address classification, and the pinned outbound HTTP
//! transport used by MCP Events verification and delivery (`mcp-events.md`).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use protocol::{
    MAX_EVENT_CALLBACK_URL_BYTES, MCP_SUBSCRIPTION_ID_HEADER, WEBHOOK_ID_HEADER,
    WEBHOOK_SIGNATURE_HEADER, WEBHOOK_TIMESTAMP_HEADER,
};
use reqwest::header::CONTENT_TYPE;
use url::{Host, Url};

/// Bound on a verification response body; only the echoed challenge is read.
const MAX_CALLBACK_RESPONSE_BYTES: usize = 16 * 1024;

/// Categorized callback failure exposed as JSON-RPC `data.reason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallbackError {
    InvalidUrl(&'static str),
    Dns,
    BlockedAddress,
    Timeout,
    Transport,
    Redirect,
    HttpStatus(u16),
    ChallengeFailed,
}

impl CallbackError {
    /// Stable, non-sensitive reason category for diagnostics and JSON-RPC error data.
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::InvalidUrl(reason) => reason,
            Self::Dns => "dns_failure",
            Self::BlockedAddress => "blocked_address",
            Self::Timeout => "timeout",
            Self::Transport => "transport",
            Self::Redirect => "redirect",
            Self::HttpStatus(_) => "http_status",
            Self::ChallengeFailed => "challenge_failed",
        }
    }
}

/// Standard Webhooks and MCP Events headers attached to one callback request.
pub(crate) struct SignedCallbackHeaders {
    pub webhook_id: String,
    pub webhook_timestamp: String,
    pub webhook_signature: String,
    pub subscription_id: String,
}

#[derive(Debug)]
pub(crate) struct CallbackResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Outbound callback transport. Production pins validated public addresses; unit tests
/// inject a direct local HTTP client so loopback receivers can be exercised without
/// relaxing the production validator.
#[derive(Clone)]
pub(crate) enum CallbackSender {
    PinnedHttp,
    #[cfg(any(test, feature = "test-support"))]
    LocalHttp(reqwest::Client),
}

impl CallbackSender {
    pub(crate) fn production() -> Self {
        Self::PinnedHttp
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn local_http() -> Self {
        let client = http_transport::build_http_client(None, None)
            .expect("the shared HTTP transport client policy builds");
        Self::LocalHttp(client)
    }

    /// Validate one callback URL under this transport's scheme policy.
    pub(crate) fn validate_url(&self, raw: &str) -> Result<Url, CallbackError> {
        match self {
            Self::PinnedHttp => validate_callback_url_syntax(raw, false),
            #[cfg(any(test, feature = "test-support"))]
            Self::LocalHttp(_) => validate_callback_url_syntax(raw, true),
        }
    }

    /// POST one signed callback request with a bounded total timeout.
    pub(crate) async fn post(
        &self,
        url: &str,
        headers: &SignedCallbackHeaders,
        body: &[u8],
        read_response_body: bool,
        timeout: Duration,
    ) -> Result<CallbackResponse, CallbackError> {
        tokio::time::timeout(timeout, async {
            let parsed = self.validate_url(url)?;
            let client = match self {
                Self::PinnedHttp => pinned_client(&parsed, timeout).await?,
                #[cfg(any(test, feature = "test-support"))]
                Self::LocalHttp(client) => client.clone(),
            };
            send_request(
                &client,
                parsed.as_str(),
                headers,
                body,
                read_response_body,
                timeout,
            )
            .await
        })
        .await
        .map_err(|_| CallbackError::Timeout)?
    }
}

async fn send_request(
    client: &reqwest::Client,
    url: &str,
    headers: &SignedCallbackHeaders,
    body: &[u8],
    read_response_body: bool,
    timeout: Duration,
) -> Result<CallbackResponse, CallbackError> {
    let request = client
        .post(url)
        .header(CONTENT_TYPE, "application/json")
        .header(WEBHOOK_ID_HEADER, &headers.webhook_id)
        .header(WEBHOOK_TIMESTAMP_HEADER, &headers.webhook_timestamp)
        .header(WEBHOOK_SIGNATURE_HEADER, &headers.webhook_signature)
        .header(MCP_SUBSCRIPTION_ID_HEADER, &headers.subscription_id)
        .timeout(timeout)
        .body(body.to_vec());
    let response = match request.send().await {
        Ok(response) => response,
        Err(error) if error.is_timeout() => return Err(CallbackError::Timeout),
        Err(_) => return Err(CallbackError::Transport),
    };
    let status = response.status().as_u16();
    let body = if read_response_body {
        match http_transport::read_limited(response, MAX_CALLBACK_RESPONSE_BYTES).await {
            Ok(bytes) => bytes.to_vec(),
            Err(http_transport::Error::ResponseTooLarge) => {
                return Err(CallbackError::ChallengeFailed)
            }
            Err(_) => return Err(CallbackError::Transport),
        }
    } else {
        Vec::new()
    };
    Ok(CallbackResponse { status, body })
}

/// Build one strict client pinned to freshly resolved, validated public addresses.
async fn pinned_client(url: &Url, timeout: Duration) -> Result<reqwest::Client, CallbackError> {
    let port = url
        .port_or_known_default()
        .ok_or(CallbackError::InvalidUrl("port_required"))?;
    let (host, addresses) = match url.host() {
        Some(Host::Domain(domain)) => {
            let mut addresses = Vec::new();
            let resolved = tokio::net::lookup_host((domain, port))
                .await
                .map_err(|_| CallbackError::Dns)?;
            for address in resolved {
                if !is_public_ip(address.ip()) {
                    return Err(CallbackError::BlockedAddress);
                }
                if !addresses.contains(&address) {
                    addresses.push(address);
                }
            }
            if addresses.is_empty() {
                return Err(CallbackError::Dns);
            }
            (Some(domain.to_owned()), addresses)
        }
        Some(Host::Ipv4(ip)) => {
            if !is_public_ip(IpAddr::V4(ip)) {
                return Err(CallbackError::BlockedAddress);
            }
            (None, Vec::new())
        }
        Some(Host::Ipv6(ip)) => {
            if !is_public_ip(IpAddr::V6(ip)) {
                return Err(CallbackError::BlockedAddress);
            }
            (None, Vec::new())
        }
        None => return Err(CallbackError::InvalidUrl("host_required")),
    };
    http_transport::build_http_client_pinned_addrs(host.as_deref(), &addresses, Some(timeout))
        .map_err(|_| CallbackError::Transport)
}

/// Validate one callback URL syntactically. Production always requires HTTPS, no embedded
/// credentials, no fragment, and the documented maximum byte length.
pub(crate) fn validate_callback_url_syntax(
    raw: &str,
    allow_http: bool,
) -> Result<Url, CallbackError> {
    if raw.len() > MAX_EVENT_CALLBACK_URL_BYTES {
        return Err(CallbackError::InvalidUrl("url_too_long"));
    }
    let url = Url::parse(raw).map_err(|_| CallbackError::InvalidUrl("invalid_url"))?;
    match url.scheme() {
        "https" => {}
        "http" if allow_http => {}
        "http" => return Err(CallbackError::InvalidUrl("https_required")),
        _ => return Err(CallbackError::InvalidUrl("https_required")),
    }
    if url.host().is_none() {
        return Err(CallbackError::InvalidUrl("host_required"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(CallbackError::InvalidUrl("credentials_not_allowed"));
    }
    if url.fragment().is_some() {
        return Err(CallbackError::InvalidUrl("fragment_not_allowed"));
    }
    Ok(url)
}

/// Whether an IP literal is a public, globally routable unicast destination.
pub(crate) fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_ipv4(ip),
        IpAddr::V6(ip) => is_public_ipv6(ip),
    }
}

fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0
        || a == 10
        || a == 127
        || a >= 224
        || (a == 100 && (b & 0xc0) == 64)
        || (a == 169 && b == 254)
        || (a == 172 && (b & 0xf0) == 16)
        || (a == 192 && b == 0 && (c == 0 || c == 2))
        || (a == 192 && b == 88 && c == 99)
        || (a == 192 && b == 168)
        || (a == 198 && (b == 18 || b == 19))
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113))
}

fn is_public_ipv6(ip: Ipv6Addr) -> bool {
    let segments = ip.segments();
    if (segments[0] & 0xe000) != 0x2000 {
        return false;
    }
    if segments[0] == 0x2001 && segments[1] <= 0x01ff {
        return false;
    }
    if segments[0] == 0x2001 && segments[1] == 0x0db8 {
        return false;
    }
    if segments[0] == 0x2002 || segments[0] == 0x3ffe {
        return false;
    }
    !(segments[0] == 0x3fff && segments[1] <= 0x0fff)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_url_rules_require_https_bounds_and_no_credentials_or_fragment() {
        assert!(validate_callback_url_syntax("https://example.test/hook", false).is_ok());
        assert_eq!(
            validate_callback_url_syntax("http://example.test/hook", false),
            Err(CallbackError::InvalidUrl("https_required"))
        );
        assert!(validate_callback_url_syntax("http://example.test/hook", true).is_ok());
        assert_eq!(
            validate_callback_url_syntax("ftp://example.test/hook", false),
            Err(CallbackError::InvalidUrl("https_required"))
        );
        assert_eq!(
            validate_callback_url_syntax("https://user:pass@example.test/hook", false),
            Err(CallbackError::InvalidUrl("credentials_not_allowed"))
        );
        assert_eq!(
            validate_callback_url_syntax("https://example.test/hook#frag", false),
            Err(CallbackError::InvalidUrl("fragment_not_allowed"))
        );
        let long = format!(
            "https://example.test/{}",
            "a".repeat(MAX_EVENT_CALLBACK_URL_BYTES)
        );
        assert_eq!(
            validate_callback_url_syntax(&long, false),
            Err(CallbackError::InvalidUrl("url_too_long"))
        );
    }

    #[test]
    fn validated_callback_url_is_normalized_for_subscription_identity() {
        let normalized =
            validate_callback_url_syntax("HTTPS://Example.Test:443/hook", false).unwrap();
        assert_eq!(normalized.as_str(), "https://example.test/hook");
    }

    #[test]
    fn non_public_ipv4_ranges_are_blocked() {
        for address in [
            "0.0.0.0",
            "10.1.2.3",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "192.0.0.1",
            "192.0.2.1",
            "192.88.99.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
        ] {
            let ip: IpAddr = address.parse().unwrap();
            assert!(!is_public_ip(ip), "{address} must not be public");
        }
        for address in ["1.1.1.1", "8.8.8.8", "93.184.216.34", "203.0.114.1"] {
            let ip: IpAddr = address.parse().unwrap();
            assert!(is_public_ip(ip), "{address} must be public");
        }
    }

    #[test]
    fn non_public_ipv6_ranges_are_blocked() {
        for address in [
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "64:ff9b::7f00:1",
            "100::1",
            "2001::1",
            "2001:2::1",
            "2001:10::1",
            "2001:20::1",
            "2001:db8::1",
            "2002:7f00:1::1",
            "3ffe::1",
            "3fff::1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "ff02::1",
        ] {
            let ip: IpAddr = address.parse().unwrap();
            assert!(!is_public_ip(ip), "{address} must not be public");
        }
        for address in ["2606:4700:4700::1111", "2001:4860:4860::8888"] {
            let ip: IpAddr = address.parse().unwrap();
            assert!(is_public_ip(ip), "{address} must be public");
        }
    }

    #[tokio::test]
    async fn production_sender_rejects_loopback_and_private_ip_literals_before_connecting() {
        let sender = CallbackSender::production();
        let headers = SignedCallbackHeaders {
            webhook_id: "msg_verification_test".to_owned(),
            webhook_timestamp: "1".to_owned(),
            webhook_signature: "v1,AAAA".to_owned(),
            subscription_id: "sub_test".to_owned(),
        };
        for url in [
            "https://127.0.0.1/hook",
            "https://10.0.0.1/hook",
            "https://[::1]/hook",
            "https://169.254.169.254/latest",
        ] {
            let error = sender
                .post(url, &headers, b"{}", true, Duration::from_millis(50))
                .await
                .unwrap_err();
            assert_eq!(error, CallbackError::BlockedAddress, "{url}");
        }
    }

    #[tokio::test]
    async fn pinned_client_connects_to_the_pinned_address_and_refuses_redirects() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buffer = [0_u8; 2048];
            let read = stream.read(&mut buffer).await.unwrap();
            let request = String::from_utf8_lossy(&buffer[..read]);
            assert!(
                request.contains(&format!("host: callback.test:{}", address.port())),
                "{request}"
            );
            stream
                .write_all(b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/elsewhere\r\nContent-Length: 0\r\n\r\n")
                .await
                .unwrap();
        });
        let client = http_transport::build_http_client_pinned_addrs(
            Some("callback.test"),
            &[address],
            Some(Duration::from_secs(2)),
        )
        .unwrap();
        let response = client
            .get(format!("http://callback.test:{}/hook", address.port()))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 302);
        server.await.unwrap();
    }
}
