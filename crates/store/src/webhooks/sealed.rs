//! Sealed secret, bearer-token, and custom-header material for dynamic webhooks:
//! AES-256-GCM sealing/opening through the Hub-local master key ring.

use std::collections::BTreeMap;

use crate::error::StoreError;
use crate::mcp_events_crypto::EventSecretKeyring;

pub(super) type SealedSecret = (Vec<u8>, Vec<u8>);
pub(super) type SecretBlobs = (Option<Vec<u8>>, Option<Vec<u8>>);
pub(super) type SecretRow = (
    Option<Vec<u8>>,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
);
pub(super) type OpenSecretFn =
    fn(&EventSecretKeyring, &[u8], &[u8], &str) -> Result<Vec<u8>, StoreError>;
pub(super) type SealSecretFn =
    fn(&EventSecretKeyring, &[u8], &str) -> Result<SealedSecret, StoreError>;

pub(super) fn parse_headers_bytes(bytes: &[u8]) -> Result<BTreeMap<String, String>, StoreError> {
    serde_json::from_slice(bytes)
        .map_err(|_| StoreError::corrupt("stored webhook headers are invalid JSON"))
}

pub(super) fn open_optional(
    keyring: &EventSecretKeyring,
    nonce: Option<Vec<u8>>,
    ciphertext: Option<Vec<u8>>,
    open: OpenSecretFn,
    id: &str,
    tolerate_unseal_failure: bool,
) -> Result<Option<Vec<u8>>, StoreError> {
    match (nonce, ciphertext) {
        (None, None) => Ok(None),
        (Some(nonce), Some(ciphertext)) => match open(keyring, &nonce, &ciphertext, id) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(_) if tolerate_unseal_failure => Ok(None),
            Err(error) => Err(error),
        },
        _ => Err(StoreError::corrupt(
            "stored webhook secret material is incomplete",
        )),
    }
}

pub(super) fn seal_secret(
    keyring: &EventSecretKeyring,
    value: Option<&[u8]>,
    id: &str,
    seal: SealSecretFn,
) -> Result<SecretBlobs, StoreError> {
    match value {
        None => Ok((None, None)),
        Some(bytes) => {
            seal(keyring, bytes, id).map(|(nonce, ciphertext)| (Some(nonce), Some(ciphertext)))
        }
    }
}

pub(super) fn seal_headers(
    keyring: &EventSecretKeyring,
    headers: &BTreeMap<String, String>,
    id: &str,
) -> Result<SecretBlobs, StoreError> {
    protocol::validate_webhook_headers(headers).map_err(StoreError::invalid)?;
    if headers.is_empty() {
        return Ok((None, None));
    }
    let bytes = serde_json::to_vec(headers)?;
    seal_secret(
        keyring,
        Some(&bytes),
        id,
        EventSecretKeyring::seal_webhook_headers,
    )
}
