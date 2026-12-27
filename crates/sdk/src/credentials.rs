//! Hub-issued Worker credential binding stored at `worker/credentials.json` (`0600`).
//! Missing or corrupt credentials fail closed: a new identity is never generated here.

use std::path::Path;

use protocol::{load_worker_credentials, CredentialsError as LoadError};
use protocol::{write_private_file_atomic, PathError};
use protocol::{ErrorResponse, PairWorkerRequest, WorkerId};

pub use protocol::WorkerCredentials;

/// Failure to load, store, or redeem a Worker credential.
#[derive(Debug, thiserror::Error)]
pub enum CredentialsError {
    #[error(transparent)]
    Load(#[from] LoadError),
    #[error("Worker credential could not be serialized")]
    Serialize(#[source] serde_json::Error),
    #[error("pairing with {url} failed: {message}")]
    Pair { url: String, message: String },
    #[error("Hub rejected pairing with status {status}: {message}")]
    PairRejected { status: u16, message: String },
    #[error("Hub returned an unusable pairing response")]
    PairResponse(#[source] serde_json::Error),
    #[error(transparent)]
    Path(#[from] PathError),
}

/// Load the stored binding, verifying `0600`-style ownership first. Never generates one.
pub fn load_credentials(path: &Path, hub: &str) -> Result<WorkerCredentials, CredentialsError> {
    Ok(load_worker_credentials(path, hub)?)
}

/// Store the binding atomically with owner-only permissions.
pub fn save_credentials(
    path: &Path,
    credentials: &WorkerCredentials,
    hub: &str,
) -> Result<(), CredentialsError> {
    if !credentials.is_complete() {
        return Err(LoadError::Incomplete(path.to_path_buf()).into());
    }
    let doc = protocol::WorkerBinding {
        hub_origin: protocol::canonical_origin(hub).ok_or(LoadError::Origin)?,
        credentials: credentials.clone(),
    };
    let bytes = serde_json::to_vec(&doc).map_err(CredentialsError::Serialize)?;
    write_private_file_atomic(path, &bytes)?;
    Ok(())
}

/// Redeem a one-time pairing code (`POST /v1/worker/pair`) and persist the issued binding.
pub async fn pair_with_hub(
    hub_url: &str,
    ca_file: Option<&Path>,
    code: &str,
    worker_id: Option<WorkerId>,
    credentials_path: &Path,
) -> Result<WorkerCredentials, CredentialsError> {
    let origin = protocol::canonical_origin(hub_url).ok_or(LoadError::Origin)?;
    if hub_url.contains(['?', '#']) {
        return Err(LoadError::Origin.into());
    }
    crate::tls::warn_plaintext_hub(hub_url);
    let http = crate::tls::build_http_client(ca_file).map_err(|error| CredentialsError::Pair {
        url: origin.clone(),
        message: error.to_string(),
    })?;
    let url = format!("{}/v1/worker/pair", hub_url.trim_end_matches('/'));
    let request = PairWorkerRequest {
        enrollment_code: code.to_owned(),
        worker_id,
    };
    let response = http
        .post(url)
        .json(&request)
        .send()
        .await
        .map_err(|error| CredentialsError::Pair {
            url: origin.clone(),
            message: http_transport::transport_message(error),
        })?;
    let status = response.status();
    let bytes = http_transport::read_limited(response, 2 * 1024 * 1024)
        .await
        .map_err(|error| CredentialsError::Pair {
            url: origin,
            message: error.to_string(),
        })?;
    if !status.is_success() {
        let message = serde_json::from_slice::<ErrorResponse>(&bytes)
            .map(|error| error.message)
            .unwrap_or_else(|_| format!("HTTP {status}"));
        return Err(CredentialsError::PairRejected {
            status: status.as_u16(),
            message,
        });
    }
    let credentials: WorkerCredentials =
        serde_json::from_slice(&bytes).map_err(CredentialsError::PairResponse)?;
    if !credentials.is_complete() {
        return Err(LoadError::Incomplete(credentials_path.to_path_buf()).into());
    }
    save_credentials(credentials_path, &credentials, hub_url)?;
    Ok(credentials)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_debug_redacts_the_bearer() {
        let credentials = WorkerCredentials {
            worker_id: WorkerId::new("0000000000000000").unwrap(),
            credential: "secret-token".into(),
        };
        let debug = format!("{credentials:?}");
        assert!(debug.contains("<redacted>"), "{debug}");
        assert!(!debug.contains("secret-token"), "{debug}");
    }
}
