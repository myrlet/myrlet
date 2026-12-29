//! Shared Worker credential document stored at `worker/credentials.json` (`0600`).
//!
//! The Worker daemon and the CLI load the same file, so the document type lives in
//! `protocol` and neither surface invents a second format. Loading fails closed: a
//! missing, corrupt, permissive, or incomplete document never yields a credential.

use std::fmt;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::id::WorkerId;
use crate::paths::{open_private_read, PathError};

/// Durable `workerId` binding plus the Worker's bearer credential.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerCredentials {
    pub worker_id: WorkerId,
    pub credential: String,
}

impl fmt::Debug for WorkerCredentials {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WorkerCredentials")
            .field("worker_id", &self.worker_id)
            .field("credential", &"<redacted>")
            .finish()
    }
}

impl WorkerCredentials {
    /// A complete binding names a canonical Worker and a bearer credential.
    pub fn is_complete(&self) -> bool {
        !self.credential.is_empty()
    }
}

/// The local destination is chosen by the operator, never taken from a Hub response.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerBinding {
    pub hub_origin: String,
    pub credentials: WorkerCredentials,
}

/// Failure to load the Worker credential document.
#[derive(Debug, thiserror::Error)]
pub enum CredentialsError {
    #[error("Worker credential belongs to a different Hub origin. Pair or import for this Hub.")]
    Origin,
    #[error("no Worker credential at {0:?}; run `myrlet pair` first")]
    Missing(PathBuf),
    #[error("Worker credential at {path:?} is unreadable: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("Worker credential at {path:?} is not a valid credential document")]
    Document {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("Worker credential at {0:?} is incomplete or not a canonical worker id")]
    Incomplete(PathBuf),
    #[error(transparent)]
    Path(#[from] PathError),
}

/// Load the stored binding, verifying the private parent and the opened `0600` file handle
/// first. Never generates one.
pub fn load_worker_binding(path: &Path, hub: &str) -> Result<WorkerBinding, CredentialsError> {
    let mut file = match open_private_read(path) {
        Ok(file) => file,
        Err(PathError::Io { source, .. }) if source.kind() == ErrorKind::NotFound => {
            return Err(CredentialsError::Missing(path.to_path_buf()))
        }
        Err(error) => return Err(error.into()),
    };
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|source| CredentialsError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    let WorkerBinding {
        hub_origin,
        credentials,
    } = serde_json::from_slice(&bytes).map_err(|source| CredentialsError::Document {
        path: path.to_path_buf(),
        source,
    })?;
    if crate::canonical_origin(hub).as_ref() != Some(&hub_origin) {
        return Err(CredentialsError::Origin);
    }
    if !credentials.is_complete() {
        return Err(CredentialsError::Incomplete(path.to_path_buf()));
    }
    Ok(WorkerBinding {
        hub_origin,
        credentials,
    })
}

/// Load the stored credentials after verifying the private parent, opened `0600` file handle,
/// and origin binding. Never generates a credential.
pub fn load_worker_credentials(
    path: &Path,
    hub: &str,
) -> Result<WorkerCredentials, CredentialsError> {
    Ok(load_worker_binding(path, hub)?.credentials)
}
