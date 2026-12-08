//! The operator-chosen Web login passphrase verifier (`authorization.md#single-web-login-credential`).
//!
//! A passphrase is never stored, logged, or sent to the Hub. The CLI derives a
//! PBKDF2-HMAC-SHA256 verifier with a fresh random salt and sends only that verifier over
//! the local Root socket. PBKDF2-HMAC-SHA256 is a standard, salted, costed password
//! verifier (RFC 8018) implemented by the maintained RustCrypto `pbkdf2` crate.
//!
//! The encoded verifier lives in the existing single Web credential slot. A legacy
//! randomly generated Web Admin Token stores a plain SHA-256 verifier there, so an
//! existing installation keeps working without a migration: `verify_web_credential`
//! recognizes both forms, and `myrlet rotate password --local` replaces either one.

use pbkdf2::pbkdf2_hmac_array;
use rand::RngCore;
use sha2::Sha256;
use subtle::ConstantTimeEq;

use crate::{hex_lower, sha256_hex};

/// Prefix identifying an encoded PBKDF2 verifier rather than a legacy SHA-256 token hash.
pub const PASSWORD_VERIFIER_PREFIX: &str = "pbkdf2-sha256";
/// PBKDF2 iteration count used for a newly chosen passphrase.
pub const PASSWORD_ITERATIONS: u32 = 600_000;
/// Random salt bytes in one verifier.
pub const PASSWORD_SALT_BYTES: usize = 16;
/// Derived key bytes in one verifier.
pub const PASSWORD_KEY_BYTES: usize = 32;
/// Minimum passphrase length, in characters.
pub const MIN_PASSWORD_CHARS: usize = 12;
/// Maximum accepted passphrase length, in bytes.
pub const MAX_PASSWORD_BYTES: usize = 1024;
/// Upper bound on an iteration count read back from storage, so a corrupt row cannot
/// turn one login into unbounded CPU work.
const MAX_STORED_ITERATIONS: u32 = 10_000_000;

/// Why a passphrase cannot be turned into a verifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PasswordError {
    /// The passphrase is shorter than [`MIN_PASSWORD_CHARS`] characters.
    #[error("the passphrase must be at least {MIN_PASSWORD_CHARS} characters")]
    TooShort,
    /// The passphrase exceeds [`MAX_PASSWORD_BYTES`] bytes.
    #[error("the passphrase must be at most {MAX_PASSWORD_BYTES} bytes")]
    TooLong,
}

/// Whether a stored value is an encoded passphrase verifier (rather than a legacy
/// 64-character SHA-256 Web Admin Token hash).
pub fn is_password_verifier(stored: &str) -> bool {
    stored.starts_with(PASSWORD_VERIFIER_PREFIX)
}

/// Derive and encode a fresh verifier for `password`.
pub fn hash_password(password: &str) -> Result<String, PasswordError> {
    if password.chars().count() < MIN_PASSWORD_CHARS {
        return Err(PasswordError::TooShort);
    }
    if password.len() > MAX_PASSWORD_BYTES {
        return Err(PasswordError::TooLong);
    }
    let mut salt = [0u8; PASSWORD_SALT_BYTES];
    rand::thread_rng().fill_bytes(&mut salt);
    let key = pbkdf2_hmac_array::<Sha256, PASSWORD_KEY_BYTES>(
        password.as_bytes(),
        &salt,
        PASSWORD_ITERATIONS,
    );
    Ok(format!(
        "{PASSWORD_VERIFIER_PREFIX}${PASSWORD_ITERATIONS}${}${}",
        hex_lower(salt),
        hex_lower(key)
    ))
}

/// Verify one presented secret against the stored Web credential verifier.
///
/// An encoded PBKDF2 verifier is checked with the costed derivation. A legacy value is the
/// lowercase hex SHA-256 of a randomly generated Web Admin Token and is compared in
/// constant time. Malformed stored values never authenticate.
pub fn verify_web_credential(stored: &str, presented: &str) -> bool {
    if presented.is_empty() {
        return false;
    }
    if is_password_verifier(stored) {
        verify_password(stored, presented)
    } else {
        let presented_hash = sha256_hex(presented.as_bytes());
        presented_hash.as_bytes().ct_eq(stored.as_bytes()).into()
    }
}

fn verify_password(stored: &str, password: &str) -> bool {
    if password.is_empty() || password.len() > MAX_PASSWORD_BYTES {
        return false;
    }
    let Some((iterations, salt, expected)) = decode_verifier(stored) else {
        return false;
    };
    let actual =
        pbkdf2_hmac_array::<Sha256, PASSWORD_KEY_BYTES>(password.as_bytes(), &salt, iterations);
    actual.ct_eq(&expected).into()
}

/// Decode `pbkdf2-sha256$<iterations>$<salt-hex>$<key-hex>`.
///
/// The salt and derived key must be exactly the documented 16 and 32 bytes; a value of any
/// other length is malformed and never authenticates.
fn decode_verifier(
    stored: &str,
) -> Option<(u32, [u8; PASSWORD_SALT_BYTES], [u8; PASSWORD_KEY_BYTES])> {
    let mut parts = stored.split('$');
    if parts.next()? != PASSWORD_VERIFIER_PREFIX {
        return None;
    }
    let iterations: u32 = parts.next()?.parse().ok()?;
    if iterations == 0 || iterations > MAX_STORED_ITERATIONS {
        return None;
    }
    let salt = decode_hex_exact::<PASSWORD_SALT_BYTES>(parts.next()?)?;
    let key = decode_hex_exact::<PASSWORD_KEY_BYTES>(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    Some((iterations, salt, key))
}

/// Decode exactly `N` bytes of lowercase or uppercase hex.
fn decode_hex_exact<const N: usize>(value: &str) -> Option<[u8; N]> {
    if value.len() != N * 2 {
        return None;
    }
    let mut bytes = [0u8; N];
    for (index, pair) in value.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        let pair = std::str::from_utf8(pair).ok()?;
        bytes[index] = u8::from_str_radix(pair, 16).ok()?;
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One encoded verifier whose salt and key are the requested byte lengths.
    fn encoded(salt_bytes: usize, key_bytes: usize) -> String {
        format!(
            "pbkdf2-sha256$10${}${}",
            "aa".repeat(salt_bytes),
            "bb".repeat(key_bytes)
        )
    }

    #[test]
    fn pbkdf2_hmac_sha256_matches_published_vectors() {
        // RFC 7914 §11 / widely published PBKDF2-HMAC-SHA256 vectors:
        // P = "password", S = "salt", dkLen = 32.
        let cases = [
            (
                1,
                "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b",
            ),
            (
                2,
                "ae4d0c95af6b46d32d0adff928f06dd02a303f8ef3c251dfd6e2d85a95474c43",
            ),
            (
                4096,
                "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a",
            ),
        ];
        for (iterations, expected) in cases {
            let output =
                pbkdf2_hmac_array::<Sha256, PASSWORD_KEY_BYTES>(b"password", b"salt", iterations);
            assert_eq!(hex_lower(output), expected, "iterations={iterations}");
        }
    }

    #[test]
    fn a_verifier_round_trips_and_rejects_a_wrong_passphrase() {
        let passphrase = "correct horse battery staple";
        let verifier = hash_password(passphrase).unwrap();
        assert!(is_password_verifier(&verifier));
        assert!(verify_web_credential(&verifier, passphrase));
        assert!(!verify_web_credential(&verifier, "incorrect horse battery"));
        assert!(!verify_web_credential(&verifier, ""));
    }

    #[test]
    fn each_verifier_uses_a_fresh_salt() {
        let first = hash_password("correct horse battery staple").unwrap();
        let second = hash_password("correct horse battery staple").unwrap();
        assert_ne!(first, second);
        assert!(verify_web_credential(
            &first,
            "correct horse battery staple"
        ));
        assert!(verify_web_credential(
            &second,
            "correct horse battery staple"
        ));
    }

    #[test]
    fn a_legacy_token_hash_still_verifies_in_constant_time() {
        let token = "a-random-web-admin-token";
        let stored = sha256_hex(token.as_bytes());
        assert!(!is_password_verifier(&stored));
        assert!(verify_web_credential(&stored, token));
        assert!(!verify_web_credential(&stored, "another-token"));
        // A malformed stored value never authenticates.
        assert!(!verify_web_credential("", token));
    }

    #[test]
    fn malformed_verifiers_never_authenticate() {
        for stored in [
            "pbkdf2-sha256$0$aa$bb",
            "pbkdf2-sha256$not-a-number$aa$bb",
            "pbkdf2-sha256$10$zz$bb",
            "pbkdf2-sha256$10$aa",
            "pbkdf2-sha256$10$aa$bb$cc",
        ] {
            assert!(
                !verify_web_credential(stored, "correct horse battery staple"),
                "{stored}"
            );
        }
    }

    #[test]
    fn only_the_exact_salt_and_key_lengths_are_accepted() {
        let passphrase = "correct horse battery staple";
        // The documented shape authenticates when the derived key is recomputed.
        let mut salt = [0u8; PASSWORD_SALT_BYTES];
        salt[0] = 0xaa;
        let key = pbkdf2_hmac_array::<Sha256, PASSWORD_KEY_BYTES>(passphrase.as_bytes(), &salt, 10);
        let valid = format!("pbkdf2-sha256$10${}${}", hex_lower(salt), hex_lower(key));
        assert!(verify_web_credential(&valid, passphrase));

        for stored in [
            encoded(PASSWORD_SALT_BYTES - 1, PASSWORD_KEY_BYTES),
            encoded(PASSWORD_SALT_BYTES + 1, PASSWORD_KEY_BYTES),
            encoded(PASSWORD_SALT_BYTES, PASSWORD_KEY_BYTES - 1),
            encoded(PASSWORD_SALT_BYTES, PASSWORD_KEY_BYTES + 1),
        ] {
            assert!(
                !verify_web_credential(&stored, passphrase),
                "accepted a malformed length: {stored}"
            );
        }
    }

    #[test]
    fn the_passphrase_length_bounds_are_enforced() {
        assert_eq!(hash_password("short").unwrap_err(), PasswordError::TooShort);
        assert!(hash_password("twelve chars").is_ok());
        assert_eq!(
            hash_password(&"x".repeat(MAX_PASSWORD_BYTES + 1)).unwrap_err(),
            PasswordError::TooLong
        );
    }
}
