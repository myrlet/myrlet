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

use protocol::{WorkerCredentials, WorkerHelloPayload};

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
    /// Validate `hub_url`, bind `credentials`, and build verified HTTP and WSS transports.
    pub fn new(
        hub_url: &str,
        credentials: WorkerCredentials,
        ca_file: Option<&Path>,
    ) -> Result<Self, SetupError> {
        if !credentials.is_complete() {
            return Err(SetupError::IncompleteCredentials);
        }
        let base_url = tls::normalize_hub_url(hub_url)?;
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
        let credentials = credentials::load_credentials(credentials_path, hub_url)?;
        Self::new(hub_url, credentials, ca_file)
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
            worker_id: WorkerId::new("0000000000000000"),
            credential: "secret".to_owned(),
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
            match HubEndpoint::new(url, credentials(), None) {
                Err(SetupError::Tls(TlsError::Url { .. })) => {}
                Err(other) => panic!("{url}: expected a URL refusal, got {other}"),
                Ok(_) => panic!("{url} must not build a safe endpoint"),
            }
        }
        let incomplete = WorkerCredentials {
            worker_id: WorkerId::new("0000000000000000"),
            credential: String::new(),
        };
        assert!(matches!(
            HubEndpoint::new("https://hub.example.com", incomplete, None),
            Err(SetupError::IncompleteCredentials)
        ));
    }

    #[test]
    fn the_safe_constructor_normalizes_an_origin_and_keeps_a_base_path() {
        let endpoint = HubEndpoint::new("https://Hub.Example:443/base/", credentials(), None)
            .expect("valid endpoint");
        assert_eq!(endpoint.base_url, "https://hub.example/base");
    }
}
