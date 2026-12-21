//! Shared verified TLS policy: Mozilla roots plus the optional `hubCaFile` PEM bundle.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rustls::RootCertStore;
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::CertificateDer;

use crate::CONNECT_TIMEOUT;

/// Failure to prepare verified native TLS or the shared HTTP client.
#[derive(Debug, thiserror::Error)]
pub enum TlsConfigError {
    #[error("TLS configuration failed: {0}")]
    Rustls(#[from] rustls::Error),
    #[error("Hub CA bundle {path:?} is unusable: {message}")]
    CaBundle { path: PathBuf, message: String },
    #[error("HTTP client setup failed: {message}")]
    Http { message: String },
}

/// Build the rustls client configuration: Mozilla roots plus `ca_file` when given.
pub fn build_tls_config(
    ca_file: Option<&Path>,
) -> Result<Arc<rustls::ClientConfig>, TlsConfigError> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if let Some(path) = ca_file {
        for certificate in read_ca_bundle(path)? {
            roots.add(certificate)?;
        }
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// Build the native reqwest client under the shared transport policy.
///
/// Certificate verification is always on; `ca_file` only adds a trusted root. Environment
/// proxies and redirects are always disabled. `timeout` optionally bounds a whole request;
/// callers that keep a streaming response open pass `None` and bound their own phases.
pub fn build_http_client(
    ca_file: Option<&Path>,
    timeout: Option<Duration>,
) -> Result<reqwest::Client, TlsConfigError> {
    let tls = build_tls_config(ca_file)?;
    let mut builder = reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .use_preconfigured_tls((*tls).clone());
    if let Some(timeout) = timeout {
        builder = builder.timeout(timeout);
    }
    builder.build().map_err(|error| TlsConfigError::Http {
        message: error.to_string(),
    })
}

/// Build a strict HTTP client pinned to one already-validated destination address.
///
/// When `host` names the URL hostname, reqwest connects to `address` while TLS still
/// verifies the original hostname (SNI and certificate). `None` is for an IP-literal URL,
/// whose host is already the destination. Redirects and environment proxies stay disabled.
pub fn build_http_client_pinned(
    host: Option<&str>,
    address: SocketAddr,
    timeout: Option<Duration>,
) -> Result<reqwest::Client, TlsConfigError> {
    build_http_client_pinned_addrs(host, &[address], timeout)
}

/// Build a strict HTTP client pinned to already-validated destination addresses.
///
/// `host` is the URL hostname used for TLS verification while every connection is
/// resolved to the supplied validated addresses. `None` is for an IP-literal URL. The
/// same no-proxy and no-redirect policy applies.
pub fn build_http_client_pinned_addrs(
    host: Option<&str>,
    addresses: &[SocketAddr],
    timeout: Option<Duration>,
) -> Result<reqwest::Client, TlsConfigError> {
    let tls = build_tls_config(None)?;
    let mut builder = reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .use_preconfigured_tls((*tls).clone());
    if let Some(host) = host {
        builder = builder.resolve_to_addrs(host, addresses);
    }
    if let Some(timeout) = timeout {
        builder = builder.timeout(timeout);
    }
    builder.build().map_err(|error| TlsConfigError::Http {
        message: error.to_string(),
    })
}

fn read_ca_bundle(path: &Path) -> Result<Vec<CertificateDer<'static>>, TlsConfigError> {
    let iterator = CertificateDer::pem_file_iter(path).map_err(|error| ca_error(path, error))?;
    let mut certificates = Vec::new();
    for entry in iterator {
        certificates.push(entry.map_err(|error| ca_error(path, error))?);
    }
    if certificates.is_empty() {
        return Err(TlsConfigError::CaBundle {
            path: path.to_path_buf(),
            message: "bundle contains no certificates".to_owned(),
        });
    }
    Ok(certificates)
}

fn ca_error(path: &Path, error: impl std::fmt::Display) -> TlsConfigError {
    TlsConfigError::CaBundle {
        path: path.to_path_buf(),
        message: error.to_string(),
    }
}
