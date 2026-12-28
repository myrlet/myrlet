//! Outbound operator webhook clients (`webhooks.md`, `mcp-events.md` trust profiles).
//!
//! `static_operator` and `admin_webhook` destinations are operator-configured. Any
//! validated absolute `https://` URL is accepted, including private and internal
//! receivers, plus the documented loopback `http://` exception. This path does not
//! resolve DNS or pin public addresses. Public-IP DNS pinning stays on dynamic
//! `remote_mcp` callbacks only.
//!
//! The shared client keeps verified TLS, disables environment proxies, and never
//! follows redirects. Each attempt still applies the delivery timeout.

use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DestinationError {
    Invalid,
}

/// Re-validate one configured operator webhook URL and return it with the shared strict
/// client. Private-network `https://` receivers are not rejected.
pub(super) fn client_for(
    raw_url: &str,
    local_client: &reqwest::Client,
) -> Result<(Url, reqwest::Client), DestinationError> {
    super::config::validate_url(raw_url).map_err(|_| DestinationError::Invalid)?;
    let url = Url::parse(raw_url).map_err(|_| DestinationError::Invalid)?;
    Ok((url, local_client.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local_client() -> reqwest::Client {
        http_transport::build_http_client(None, None).unwrap()
    }

    #[test]
    fn private_network_https_operator_urls_are_not_rejected_by_public_ip_pinning() {
        let local = local_client();
        for url in [
            "https://10.1.2.3/hook",
            "https://172.16.4.4/hook",
            "https://192.168.1.5/hook",
            "https://169.254.169.254/hook",
            "https://[fd00::1]/hook",
            "https://[fe80::1]/hook",
            "https://hooks.internal.example/hook",
            "https://8.8.8.8/hook",
            "http://127.0.0.1:9000/hook",
            "http://localhost:9000/hook",
            "http://[::1]:9000/hook",
            "https://127.0.0.1:8443/hook",
        ] {
            assert!(client_for(url, &local).is_ok(), "{url}");
        }
    }

    #[test]
    fn non_loopback_http_and_unsafe_urls_stay_invalid() {
        let local = local_client();
        for url in [
            "http://10.0.0.5/hook",
            "http://192.168.1.5/hook",
            "http://169.254.169.254/latest",
            "http://hooks.example.com/hook",
            "ftp://hooks.example.com/hook",
            "https://user:secret@hooks.example.com/hook",
        ] {
            assert_eq!(
                client_for(url, &local).err(),
                Some(DestinationError::Invalid),
                "{url}"
            );
        }
    }
}
