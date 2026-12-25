//! Hub-local at-rest encryption for durable MCP Events signing secrets.
//!
//! Signing keys are usable secrets, so the Hub encrypts each one with AES-256-GCM under a
//! private Hub-local master key file (`MYRLET_HOME/hub/mcp-events.key`, mode `0600`). The
//! key file is deliberately outside `hub.sqlite` and is never included in backups, exports,
//! CLI output, or diagnostics.

use std::io::ErrorKind;
use std::path::Path;

use protocol::{verify_private_file, write_private_file_atomic};
use ring::aead::{self, Aad, LessSafeKey, Nonce, UnboundKey};

use crate::error::StoreError;

/// Private master-key file name inside `MYRLET_HOME/hub`.
pub const EVENT_SECRET_KEY_FILE: &str = "mcp-events.key";
/// Master-key entropy in bytes (AES-256 key).
const MASTER_KEY_BYTES: usize = 32;
/// AES-GCM nonce length in bytes.
const NONCE_BYTES: usize = 12;
/// Domain separator binding ciphertext to one subscription row.
const AAD_PREFIX: &[u8] = b"myrlet.mcp-events.subscription.secret.v1\0";
/// Domain separator binding dynamic webhook signing-secret ciphertext to its row.
const WEBHOOK_SECRET_AAD_PREFIX: &[u8] = b"myrlet.webhook.secret.v1\0";
/// Domain separator binding dynamic webhook bearer-token ciphertext to its row.
const WEBHOOK_BEARER_AAD_PREFIX: &[u8] = b"myrlet.webhook.bearer.v1\0";
/// Domain separator binding dynamic webhook custom-header ciphertext to its row.
const WEBHOOK_HEADERS_AAD_PREFIX: &[u8] = b"myrlet.webhook.headers.v1\0";

/// Hub-local master key that seals and opens subscription signing keys.
#[derive(Clone)]
pub(crate) struct EventSecretKeyring {
    key: [u8; MASTER_KEY_BYTES],
}

impl EventSecretKeyring {
    /// Load the Hub's master key, creating a private one on first use.
    pub(crate) fn load_or_create(hub_dir: &Path) -> Result<Self, StoreError> {
        let path = hub_dir.join(EVENT_SECRET_KEY_FILE);
        verify_private_file(&path)?;
        match std::fs::read(&path) {
            Ok(bytes) => Self::from_master_bytes(&bytes),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let key: [u8; MASTER_KEY_BYTES] = rand::random();
                write_private_file_atomic(&path, &key)?;
                // Read back what is installed so concurrent initializers converge on one key.
                let bytes = std::fs::read(&path).map_err(|_| {
                    StoreError::internal("the MCP Events signing master key could not be read")
                })?;
                Self::from_master_bytes(&bytes)
            }
            Err(_) => Err(StoreError::internal(
                "the MCP Events signing master key could not be read",
            )),
        }
    }

    /// A process-local key for in-memory stores; never persisted.
    pub(crate) fn ephemeral() -> Self {
        Self {
            key: rand::random(),
        }
    }

    fn from_master_bytes(bytes: &[u8]) -> Result<Self, StoreError> {
        let key: [u8; MASTER_KEY_BYTES] = bytes.try_into().map_err(|_| {
            StoreError::internal("the MCP Events signing master key has an invalid length")
        })?;
        Ok(Self { key })
    }

    /// Seal one signing key for a subscription row.
    pub(crate) fn seal(
        &self,
        plaintext: &[u8],
        subscription_id: &str,
    ) -> Result<(Vec<u8>, Vec<u8>), StoreError> {
        self.seal_with_aad(plaintext, &aad(AAD_PREFIX, subscription_id))
    }

    /// Open one stored signing key for a subscription row.
    pub(crate) fn open(
        &self,
        nonce: &[u8],
        ciphertext: &[u8],
        subscription_id: &str,
    ) -> Result<Vec<u8>, StoreError> {
        self.open_with_aad(nonce, ciphertext, &aad(AAD_PREFIX, subscription_id))
    }

    /// Seal one dynamic webhook signing secret for its row.
    pub(crate) fn seal_webhook_secret(
        &self,
        plaintext: &[u8],
        webhook_id: &str,
    ) -> Result<(Vec<u8>, Vec<u8>), StoreError> {
        self.seal_with_aad(plaintext, &aad(WEBHOOK_SECRET_AAD_PREFIX, webhook_id))
    }

    /// Open one stored dynamic webhook signing secret for its row.
    pub(crate) fn open_webhook_secret(
        &self,
        nonce: &[u8],
        ciphertext: &[u8],
        webhook_id: &str,
    ) -> Result<Vec<u8>, StoreError> {
        self.open_with_aad(
            nonce,
            ciphertext,
            &aad(WEBHOOK_SECRET_AAD_PREFIX, webhook_id),
        )
    }

    /// Seal one dynamic webhook bearer token for its row.
    pub(crate) fn seal_webhook_bearer(
        &self,
        plaintext: &[u8],
        webhook_id: &str,
    ) -> Result<(Vec<u8>, Vec<u8>), StoreError> {
        self.seal_with_aad(plaintext, &aad(WEBHOOK_BEARER_AAD_PREFIX, webhook_id))
    }

    /// Open one stored dynamic webhook bearer token for its row.
    pub(crate) fn open_webhook_bearer(
        &self,
        nonce: &[u8],
        ciphertext: &[u8],
        webhook_id: &str,
    ) -> Result<Vec<u8>, StoreError> {
        self.open_with_aad(
            nonce,
            ciphertext,
            &aad(WEBHOOK_BEARER_AAD_PREFIX, webhook_id),
        )
    }

    /// Seal one dynamic webhook custom-header map for its row.
    pub(crate) fn seal_webhook_headers(
        &self,
        plaintext: &[u8],
        webhook_id: &str,
    ) -> Result<(Vec<u8>, Vec<u8>), StoreError> {
        self.seal_with_aad(plaintext, &aad(WEBHOOK_HEADERS_AAD_PREFIX, webhook_id))
    }

    /// Open one stored dynamic webhook custom-header map for its row.
    pub(crate) fn open_webhook_headers(
        &self,
        nonce: &[u8],
        ciphertext: &[u8],
        webhook_id: &str,
    ) -> Result<Vec<u8>, StoreError> {
        self.open_with_aad(
            nonce,
            ciphertext,
            &aad(WEBHOOK_HEADERS_AAD_PREFIX, webhook_id),
        )
    }

    fn seal_with_aad(
        &self,
        plaintext: &[u8],
        aad: &[u8],
    ) -> Result<(Vec<u8>, Vec<u8>), StoreError> {
        let key = self.aead_key()?;
        let mut nonce = [0_u8; NONCE_BYTES];
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut nonce);
        let mut ciphertext = plaintext.to_vec();
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad),
            &mut ciphertext,
        )
        .map_err(|_| StoreError::internal("the Hub secret could not be sealed"))?;
        Ok((nonce.to_vec(), ciphertext))
    }

    fn open_with_aad(
        &self,
        nonce: &[u8],
        ciphertext: &[u8],
        aad: &[u8],
    ) -> Result<Vec<u8>, StoreError> {
        let nonce: [u8; NONCE_BYTES] = nonce
            .try_into()
            .map_err(|_| StoreError::internal("a stored secret nonce has an invalid length"))?;
        let key = self.aead_key()?;
        let mut plaintext = ciphertext.to_vec();
        let opened = key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(aad),
                &mut plaintext,
            )
            .map_err(|_| StoreError::internal("a stored secret could not be opened"))?;
        Ok(opened.to_vec())
    }

    fn aead_key(&self) -> Result<LessSafeKey, StoreError> {
        let unbound = UnboundKey::new(&aead::AES_256_GCM, &self.key)
            .map_err(|_| StoreError::internal("the MCP Events signing master key is invalid"))?;
        Ok(LessSafeKey::new(unbound))
    }
}

fn aad(prefix: &[u8], id: &str) -> Vec<u8> {
    let mut aad = Vec::with_capacity(prefix.len() + id.len());
    aad.extend_from_slice(prefix);
    aad.extend_from_slice(id.as_bytes());
    aad
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_secrets_round_trip_only_with_the_same_key_and_row() {
        let keyring = EventSecretKeyring::ephemeral();
        let secret = vec![9_u8; 32];
        let (nonce, ciphertext) = keyring.seal(&secret, "sub_one").unwrap();
        assert_ne!(ciphertext, secret);
        assert_eq!(
            keyring.open(&nonce, &ciphertext, "sub_one").unwrap(),
            secret
        );
        assert!(keyring.open(&nonce, &ciphertext, "sub_two").is_err());
        let other = EventSecretKeyring::ephemeral();
        assert!(other.open(&nonce, &ciphertext, "sub_one").is_err());
        let mut tampered = ciphertext.clone();
        tampered[0] ^= 0xff;
        assert!(keyring.open(&nonce, &tampered, "sub_one").is_err());
    }

    #[test]
    fn the_master_key_file_is_private_and_reloaded_stably() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let first = EventSecretKeyring::load_or_create(dir.path()).unwrap();
        let path = dir.path().join(EVENT_SECRET_KEY_FILE);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 32);
        let second = EventSecretKeyring::load_or_create(dir.path()).unwrap();
        let (nonce, ciphertext) = first.seal(&[3_u8; 32], "sub_one").unwrap();
        assert_eq!(
            second.open(&nonce, &ciphertext, "sub_one").unwrap(),
            vec![3_u8; 32]
        );
    }
}
