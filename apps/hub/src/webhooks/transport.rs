//! Outbound webhook destination validation and pinned HTTP clients (`webhooks.md`):
//! every non-loopback destination resolves to public addresses that are pinned for the
//! attempt, reusing the MCP callback public-IP policy. The documented loopback `http://`
//! local-receiver exception uses the shared local client instead.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use url::{Host, Url};

use crate::mcp::events::callback::is_public_ip;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DestinationError {
    Invalid,
    Dns,
    Blocked,
    Transport,
}

enum Destination {
    Local,
    Pinned {
        host: Option<String>,
        addresses: Vec<SocketAddr>,
    },
}

/// Validate one configured webhook URL and return the URL with the client that may connect
/// to it: the shared local client for a loopback local receiver, otherwise a strict client
/// pinned to freshly resolved public addresses.
pub(super) async fn client_for(
    raw_url: &str,
    local_client: &reqwest::Client,
    timeout: Duration,
) -> Result<(Url, reqwest::Client), DestinationError> {
    super::config::validate_url(raw_url).map_err(|_| DestinationError::Invalid)?;
    let url = Url::parse(raw_url).map_err(|_| DestinationError::Invalid)?;
    match resolve_destination(&url).await? {
        Destination::Local => Ok((url, local_client.clone())),
        Destination::Pinned { host, addresses } => {
            let client = http_transport::build_http_client_pinned_addrs(
                host.as_deref(),
                &addresses,
                Some(timeout),
            )
            .map_err(|_| DestinationError::Transport)?;
            Ok((url, client))
        }
    }
}

async fn resolve_destination(url: &Url) -> Result<Destination, DestinationError> {
    let host = url.host().ok_or(DestinationError::Invalid)?;
    if super::config::loopback(host.clone()) {
        return Ok(Destination::Local);
    }
    if url.scheme() != "https" {
        return Err(DestinationError::Invalid);
    }
    let port = url
        .port_or_known_default()
        .ok_or(DestinationError::Invalid)?;
    match host {
        Host::Domain(domain) => {
            let resolved = tokio::net::lookup_host((domain, port))
                .await
                .map_err(|_| DestinationError::Dns)?;
            let addresses = classify_resolved(resolved)?;
            Ok(Destination::Pinned {
                host: Some(domain.to_owned()),
                addresses,
            })
        }
        Host::Ipv4(address) => {
            require_public(IpAddr::V4(address))?;
            Ok(Destination::Pinned {
                host: None,
                addresses: Vec::new(),
            })
        }
        Host::Ipv6(address) => {
            require_public(IpAddr::V6(address))?;
            Ok(Destination::Pinned {
                host: None,
                addresses: Vec::new(),
            })
        }
    }
}

/// Reject the whole hostname when any resolved address is non-public, and deduplicate the
/// pinned address list. An empty DNS answer is a retryable lookup failure.
fn classify_resolved(
    resolved: impl IntoIterator<Item = SocketAddr>,
) -> Result<Vec<SocketAddr>, DestinationError> {
    let mut pinned = Vec::new();
    for address in resolved {
        require_public(address.ip())?;
        if !pinned.contains(&address) {
            pinned.push(address);
        }
    }
    if pinned.is_empty() {
        return Err(DestinationError::Dns);
    }
    Ok(pinned)
}

fn require_public(ip: IpAddr) -> Result<(), DestinationError> {
    if is_public_ip(ip) {
        Ok(())
    } else {
        Err(DestinationError::Blocked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr(raw: &str) -> SocketAddr {
        raw.parse().unwrap()
    }

    fn local_client() -> reqwest::Client {
        http_transport::build_http_client(None, None).unwrap()
    }

    #[test]
    fn resolved_addresses_must_all_be_public_and_are_deduplicated() {
        let public = [
            addr("93.184.216.34:443"),
            addr("[2606:4700:4700::1111]:443"),
        ];
        assert_eq!(
            classify_resolved(public.into_iter()).unwrap(),
            public.to_vec()
        );
        assert_eq!(
            classify_resolved([addr("93.184.216.34:443"), addr("93.184.216.34:443")].into_iter())
                .unwrap(),
            vec![addr("93.184.216.34:443")]
        );
        for blocked in [
            "10.1.2.3:443",
            "169.254.169.254:443",
            "172.16.0.1:443",
            "192.168.1.1:443",
            "[::1]:443",
            "[fd00::1]:443",
            "[fe80::1]:443",
        ] {
            assert_eq!(
                classify_resolved([addr("93.184.216.34:443"), addr(blocked)].into_iter()),
                Err(DestinationError::Blocked),
                "{blocked}"
            );
        }
        assert_eq!(
            classify_resolved(std::iter::empty()),
            Err(DestinationError::Dns)
        );
    }

    #[tokio::test]
    async fn loopback_local_receiver_is_the_only_non_public_exception() {
        let local = local_client();
        let timeout = Duration::from_millis(50);
        for url in [
            "http://127.0.0.1:9000/hook",
            "http://localhost:9000/hook",
            "http://[::1]:9000/hook",
            "https://127.0.0.1:8443/hook",
        ] {
            assert!(client_for(url, &local, timeout).await.is_ok(), "{url}");
        }
        for url in [
            "http://10.0.0.5/hook",
            "https://10.0.0.5/hook",
            "https://169.254.169.254/latest",
            "https://192.168.1.5/hook",
            "https://[fd00::1]/hook",
            "https://[fe80::1]/hook",
        ] {
            let error = client_for(url, &local, timeout).await.err();
            assert!(
                matches!(
                    error,
                    Some(DestinationError::Invalid | DestinationError::Blocked)
                ),
                "{url}: {error:?}"
            );
        }
        assert!(client_for("https://8.8.8.8/hook", &local, timeout)
            .await
            .is_ok());
    }
}
