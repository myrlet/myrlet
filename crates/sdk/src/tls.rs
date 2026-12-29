//! Mandatory TLS verification for Hub links: Mozilla roots plus the optional
//! `worker.yaml` `hubCaFile` PEM bundle. No insecure mode exists.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use url::{Host, Url};

/// Bound every Hub HTTP call and local control request so a stalled peer cannot wedge the
/// Worker forever.
pub const HTTP_TIMEOUT: Duration = http_transport::REQUEST_TIMEOUT;
/// Bound every Hub connection, including TCP, TLS, and the WSS upgrade.
pub const CONNECT_TIMEOUT: Duration = http_transport::CONNECT_TIMEOUT;

/// Failure to prepare verified Hub transport.
#[derive(Debug, thiserror::Error)]
pub enum TlsError {
    #[error("TLS configuration failed: {0}")]
    Rustls(#[from] rustls::Error),
    #[error("hub URL is unusable: {message}")]
    Url { message: String },
    #[error("Hub CA bundle {path:?} is unusable: {message}")]
    CaBundle { path: PathBuf, message: String },
    #[error("HTTP client setup failed: {message}")]
    Http { message: String },
}

impl From<http_transport::TlsConfigError> for TlsError {
    fn from(error: http_transport::TlsConfigError) -> Self {
        match error {
            http_transport::TlsConfigError::Rustls(error) => Self::Rustls(error),
            http_transport::TlsConfigError::CaBundle { path, message } => {
                Self::CaBundle { path, message }
            }
            http_transport::TlsConfigError::Http { message } => Self::Http { message },
        }
    }
}

/// Warn before sending credentials over a non-loopback plaintext connection.
///
/// The daemon logs this through tracing. A CLI that has no subscriber installed must render
/// [`plaintext_hub_warning`] itself instead, or the warning is silently lost.
pub fn warn_plaintext_hub(hub_url: &str) {
    if let Some(warning) = plaintext_hub_warning(hub_url) {
        tracing::warn!("{warning}");
    }
}

/// The warning text for a non-loopback plaintext Hub URL, or `None` when the connection is
/// loopback or TLS.
///
/// This is the transport-policy decision itself, kept separate from how it is reported so an
/// embedder can surface it on its own output stream. It never contains the URL, a code, or a
/// credential.
pub fn plaintext_hub_warning(hub_url: &str) -> Option<&'static str> {
    non_loopback_plaintext(hub_url)
        .then_some("warning: Hub uses plaintext HTTP outside loopback; credentials are unencrypted")
}

fn non_loopback_plaintext(hub_url: &str) -> bool {
    let Ok(url) = Url::parse(hub_url) else {
        return false;
    };
    if url.scheme() != "http" {
        return false;
    }
    match url.host() {
        Some(Host::Ipv4(ip)) => !ip.is_loopback(),
        Some(Host::Ipv6(ip)) => !ip.is_loopback(),
        Some(Host::Domain(host)) => !host.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

/// Build the rustls client configuration: Mozilla roots plus `ca_file` when given.
pub fn build_tls_config(ca_file: Option<&Path>) -> Result<Arc<rustls::ClientConfig>, TlsError> {
    Ok(http_transport::build_tls_config(ca_file)?)
}

/// Build the reqwest client used for Pairing and Progress/Lifecycle/Result reporting. Certificate
/// verification is always on; `ca_file` only *adds* a trusted root. HTTP and WSS share one
/// TLS configuration, one PEM parser, no environment proxy, and no redirect following.
pub fn build_http_client(ca_file: Option<&Path>) -> Result<reqwest::Client, TlsError> {
    Ok(http_transport::build_http_client(
        ca_file,
        Some(HTTP_TIMEOUT),
    )?)
}

/// Validate and normalize an absolute HTTP(S) Hub base URL for SDK transport.
///
/// Rejects a relative URL, a non-HTTP(S) scheme, embedded userinfo, a query, or a fragment.
/// The host is canonicalized and trailing slashes are removed while any base path is kept.
pub fn normalize_hub_url(raw: &str) -> Result<String, TlsError> {
    let parsed = Url::parse(raw.trim()).map_err(|error| TlsError::Url {
        message: error.to_string(),
    })?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(TlsError::Url {
            message: "expected an absolute HTTP(S) Hub URL without credentials, query, or fragment"
                .to_owned(),
        });
    }
    Ok(parsed.as_str().trim_end_matches('/').to_owned())
}

/// `http://` → `ws://` and `https://` → `wss://`, targeting the WSS upgrade route.
pub fn hub_ws_url(hub_http_url: &str) -> Result<String, TlsError> {
    let mut url = Url::parse(hub_http_url).map_err(|error| TlsError::Url {
        message: error.to_string(),
    })?;
    let scheme = match url.scheme() {
        "http" => "ws",
        "https" => "wss",
        other => {
            return Err(TlsError::Url {
                message: format!("unsupported scheme {other:?}; use http or https"),
            })
        }
    };
    url.set_scheme(scheme).map_err(|()| TlsError::Url {
        message: "cannot rewrite the Hub URL scheme".to_owned(),
    })?;
    if url.host_str().is_none() {
        return Err(TlsError::Url {
            message: "Hub URL has no host".to_owned(),
        });
    }
    let base = url.path().trim_end_matches('/').to_owned();
    url.set_path(&format!("{base}/v1/worker/connect"));
    url.set_query(None);
    url.set_fragment(None);
    Ok(url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejected_hub_urls_do_not_echo_the_supplied_url_or_secrets() {
        for raw in [
            "https://alice:example-password@hub.example.com/base",
            "https://hub.example.com/base?token=query-secret",
            "https://hub.example.com/base#fragment-secret",
            "not a url with secret",
        ] {
            let error = normalize_hub_url(raw).expect_err("rejected URL");
            assert!(matches!(error, TlsError::Url { .. }));
            let text = error.to_string();
            assert!(!text.contains(raw), "original URL echoed: {text}");
            for secret in [
                "alice",
                "example-password",
                "query-secret",
                "fragment-secret",
            ] {
                assert!(!text.contains(secret), "{secret} echoed: {text}");
            }
        }
    }

    #[test]
    fn plaintext_warning_distinguishes_loopback_and_tls() {
        for url in [
            "http://127.0.0.1:4140",
            "http://[::1]:4140",
            "http://localhost",
            "https://hub.example.com",
        ] {
            assert!(!non_loopback_plaintext(url), "{url}");
        }
        for url in ["http://hub.example.com", "http://192.168.1.1", "http://hub"] {
            assert!(non_loopback_plaintext(url), "{url}");
        }
    }
}
