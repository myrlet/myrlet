//! Safe, origin-bound construction of the SDK transports for one Hub and Worker credential.
//!
//! A [`HubEndpoint`] validates the Hub URL, binds one complete Worker credential to it, and
//! builds both the verifying HTTP client and WSS TLS configuration from the same optional
//! operator CA bundle. It never follows redirects, never uses an environment proxy, and
//! exposes no way to replace either the origin or the bearer after construction. Callers
//! that already own a verified credential file should use [`HubEndpoint::from_credentials_file`],
//! which also checks that the stored binding names the same Hub origin.

use std::path::Path;
use std::sync::Arc;

use protocol::{WorkerBinding, WorkerCredentials, WorkerHelloPayload};

use crate::credentials;
use crate::reporting::HubReporter;
use crate::session::{self, HandshakeError, Registered};
use crate::tls::{self, TlsError};

/// Failure to construct a safe, origin-bound SDK transport.
#[derive(Debug, thiserror::Error)]
pub enum SetupError {
    #[error(transparent)]
    Tls(#[from] TlsError),
    #[error(transparent)]
    Credentials(#[from] credentials::CredentialsError),
    #[error("Worker credential belongs to a different Hub origin. Pair or import for this Hub.")]
    Origin,
    #[error("Worker credentials are incomplete")]
    IncompleteCredentials,
}

/// One verified Hub transport bound to one Worker credential.
#[derive(Clone)]
pub struct HubEndpoint {
    base_url: String,
    credentials: WorkerCredentials,
    tls: Arc<rustls::ClientConfig>,
    http: reqwest::Client,
}

impl HubEndpoint {
    /// Validate `hub_url`, require `binding` to name its canonical origin, and build verified
    /// HTTP and WSS transports from the bound credentials.
    ///
    /// A non-loopback plaintext origin logs the transport warning through `tracing`.
    /// Embedders without a tracing subscriber must render [`Self::plaintext_warning`]
    /// themselves before connecting so the warning is not lost.
    pub fn new(
        hub_url: &str,
        binding: WorkerBinding,
        ca_file: Option<&Path>,
    ) -> Result<Self, SetupError> {
        let base_url = tls::normalize_hub_url(hub_url)?;
        let expected_origin = protocol::canonical_origin(&base_url).ok_or(SetupError::Origin)?;
        if binding.hub_origin != expected_origin {
            return Err(SetupError::Origin);
        }
        let credentials = binding.credentials;
        if !credentials.is_complete() {
            return Err(SetupError::IncompleteCredentials);
        }
        tls::warn_plaintext_hub(&base_url);
        let tls = tls::build_tls_config(ca_file)?;
        let http = tls::build_http_client(ca_file)?;
        Ok(Self {
            base_url,
            credentials,
            tls,
            http,
        })
    }

    /// Load a stored credential after verifying its Hub-origin binding, then build the
    /// origin-bound transports. A credential paired for another origin fails closed.
    pub fn from_credentials_file(
        hub_url: &str,
        credentials_path: &Path,
        ca_file: Option<&Path>,
    ) -> Result<Self, SetupError> {
        let binding = protocol::load_worker_binding(credentials_path, hub_url)
            .map_err(credentials::CredentialsError::Load)?;
        Self::new(hub_url, binding, ca_file)
    }

    /// The warning text for a non-loopback plaintext Hub origin, or `None` when the
    /// connection is loopback or TLS.
    ///
    /// [`Self::new`] already logs this through `tracing`; expose it on the embedder's output
    /// stream when no tracing subscriber is installed.
    pub fn plaintext_warning(&self) -> Option<&'static str> {
        tls::plaintext_hub_warning(&self.base_url)
    }

    /// The Worker-authenticated reporter bound to this endpoint's origin and credential.
    pub fn reporter(&self) -> HubReporter {
        HubReporter::new(
            self.base_url.clone(),
            self.credentials.credential.clone(),
            self.http.clone(),
        )
    }

    /// Connect the Worker WSS session with the same verified TLS policy and origin.
    pub async fn connect_and_register(
        &self,
        hello: WorkerHelloPayload,
    ) -> Result<Registered, HandshakeError> {
        session::connect_and_register(&self.base_url, &self.credentials, &self.tls, hello).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::{WorkerCredentials, WorkerId};

    fn credentials() -> WorkerCredentials {
        WorkerCredentials {
            worker_id: WorkerId::new("0000000000000000").unwrap(),
            credential: "secret".to_owned(),
        }
    }

    fn binding(hub_origin: &str) -> WorkerBinding {
        WorkerBinding {
            hub_origin: hub_origin.to_owned(),
            credentials: credentials(),
        }
    }

    #[test]
    fn the_safe_constructor_rejects_unusable_hub_urls_and_incomplete_credentials() {
        for url in [
            "not a url",
            "ftp://hub.example.com",
            "https://user@hub.example.com",
            "https://hub.example.com/?query=1",
            "https://hub.example.com/#fragment",
        ] {
            match HubEndpoint::new(url, binding("https://hub.example.com"), None) {
                Err(SetupError::Tls(TlsError::Url { .. })) => {}
                Err(other) => panic!("{url}: expected a URL refusal, got {other}"),
                Ok(_) => panic!("{url} must not build a safe endpoint"),
            }
        }
        let incomplete = WorkerBinding {
            hub_origin: "https://hub.example.com".to_owned(),
            credentials: WorkerCredentials {
                worker_id: WorkerId::new("0000000000000000").unwrap(),
                credential: String::new(),
            },
        };
        assert!(matches!(
            HubEndpoint::new("https://hub.example.com", incomplete, None),
            Err(SetupError::IncompleteCredentials)
        ));
    }

    #[test]
    fn the_safe_constructor_normalizes_an_origin_and_keeps_a_base_path() {
        let endpoint = HubEndpoint::new(
            "https://Hub.Example:443/base/",
            binding("https://hub.example"),
            None,
        )
        .expect("valid endpoint");
        assert_eq!(endpoint.base_url, "https://hub.example/base");
    }

    #[test]
    fn the_safe_constructor_rejects_a_nonmatching_or_noncanonical_origin_binding() {
        for candidate in [
            binding("https://other.example"),
            binding("https://hub.example.com:443"),
            binding("https://hub.example.com/path"),
        ] {
            assert!(matches!(
                HubEndpoint::new("https://hub.example.com", candidate, None),
                Err(SetupError::Origin)
            ));
        }
    }

    #[test]
    fn the_safe_constructor_surfaces_the_non_loopback_plaintext_warning() {
        let plaintext = HubEndpoint::new(
            "http://hub.example.com:4140",
            binding("http://hub.example.com:4140"),
            None,
        )
        .expect("valid plaintext endpoint");
        assert_eq!(
            plaintext.plaintext_warning(),
            tls::plaintext_hub_warning("http://hub.example.com:4140")
        );
        assert!(
            plaintext.plaintext_warning().is_some(),
            "a non-loopback HTTP origin must warn"
        );
        for url in [
            "http://127.0.0.1:4140",
            "http://[::1]:4140",
            "http://localhost:4140",
            "https://hub.example.com",
        ] {
            let endpoint = HubEndpoint::new(
                url,
                binding(&protocol::canonical_origin(url).expect("valid origin")),
                None,
            )
            .expect("valid endpoint");
            assert_eq!(endpoint.plaintext_warning(), None, "{url}");
        }
    }
}
