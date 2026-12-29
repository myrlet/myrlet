//! Same-origin enforcement for cookie-authenticated writes and the native Web login form.

use axum::http::HeaderMap;

use crate::error::ApiError;

/// Reject a state-changing request whose `Origin` is missing or not this Hub.
pub(super) fn ensure_same_origin(headers: &HeaderMap) -> Result<(), ApiError> {
    let origin = headers
        .get(axum::http::header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| {
            ApiError::forbidden("a same-origin Origin header is required", "admin", "admin")
        })?;
    if origin_matches(origin, headers) {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "the request origin does not match this Hub",
            "admin",
            "admin",
        ))
    }
}

/// Whether `origin` names this request's own scheme and authority.
pub(super) fn origin_matches(origin: &str, headers: &HeaderMap) -> bool {
    let Some(host) = headers
        .get(axum::http::header::HOST)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let scheme = if request_is_https(headers) {
        "https"
    } else {
        "http"
    };
    let Some(expected) = canonical_host_origin(scheme, host) else {
        return false;
    };
    protocol::canonical_origin(origin) == Some(expected)
}

/// Canonical `scheme://host[:port]` origin for a `Host` header authority.
///
/// The header carries a bare authority only: a path, query, fragment, userinfo, backslash,
/// control character, or whitespace is malformed and rejected before the same HTTP(S) origin
/// canonicalizer used for `Origin` sees it. Default ports, host case, and IPv6 spellings then
/// normalize identically on both sides.
fn canonical_host_origin(scheme: &str, host: &str) -> Option<String> {
    if host.is_empty()
        || host.bytes().any(|byte| {
            byte.is_ascii_whitespace()
                || byte.is_ascii_control()
                || matches!(byte, b'/' | b'\\' | b'?' | b'#' | b'@')
        })
    {
        return None;
    }
    protocol::canonical_origin(&format!("{scheme}://{host}"))
}

/// Whether the request reached the Hub over HTTPS (directly or via a trusted proxy).
pub(super) fn request_is_https(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|proto| proto.eq_ignore_ascii_case("https"))
}

#[cfg(test)]
mod tests {
    use axum::http::{header, HeaderMap, HeaderName, HeaderValue};

    use super::origin_matches;

    fn with_host(host: Option<&str>, forwarded_proto: Option<&str>) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in [
            (header::HOST, host),
            (
                HeaderName::from_static("x-forwarded-proto"),
                forwarded_proto,
            ),
        ] {
            if let Some(value) = value {
                headers.insert(
                    name,
                    HeaderValue::from_str(value).expect("valid header value"),
                );
            }
        }
        headers
    }

    #[test]
    fn matching_origins_compare_canonical_authorities() {
        for (origin, host, proto) in [
            ("http://127.0.0.1:4140", "127.0.0.1:4140", None),
            ("http://Hub.Example:80", "hub.example", None),
            ("https://hub.example", "HUB.example:443", Some("https")),
            ("https://Hub.Example:443", "hub.example", Some("HTTPS")),
            ("http://[::1]:4140", "[0:0:0:0:0:0:0:1]:4140", None),
            ("https://[::1]", "[::1]:443", Some("https")),
            (
                "https://[2001:DB8::1]",
                "[2001:0db8:0:0:0:0:0:1]:443",
                Some("https"),
            ),
        ] {
            assert!(
                origin_matches(origin, &with_host(Some(host), proto)),
                "{origin} should match Host {host:?} with proto {proto:?}"
            );
        }
    }

    #[test]
    fn differing_schemes_hosts_and_ports_do_not_match() {
        for (origin, host, proto) in [
            ("https://hub.example", "hub.example", None),
            ("http://hub.example", "hub.example", Some("https")),
            ("http://hub.example:4140", "hub.example:4141", None),
            ("http://hub.example", "other.example", None),
            ("http://[::1]:4140", "[::2]:4140", None),
            ("null", "hub.example", None),
        ] {
            assert!(
                !origin_matches(origin, &with_host(Some(host), proto)),
                "{origin} must not match Host {host:?} with proto {proto:?}"
            );
        }
        assert!(!origin_matches("http://hub.example", &HeaderMap::new()));
    }

    #[test]
    fn malformed_host_authorities_are_rejected() {
        for host in [
            "",
            "hub.example/path",
            "hub.example?query",
            "hub.example#fragment",
            "user@hub.example",
            "@hub.example",
            "hub.example\\path",
            "hub example",
            " hub.example",
            "hub.example ",
            "hub.example\t",
            "hub.example:notaport",
            "[::1",
            "[]",
            ":443",
            "https://hub.example",
        ] {
            assert!(
                !origin_matches("https://hub.example", &with_host(Some(host), Some("https"))),
                "malformed Host {host:?} must not match"
            );
        }
    }
}
