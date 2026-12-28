//! Minimal JWT/JWKS verification for the Remote MCP OAuth 2.1 Resource Server.
//!
//! Supports `RS256` (RSA PKCS#1 v1.5 with SHA-256) and `ES256` (ECDSA P-256 with SHA-256)
//! using `ring`, and validates `iss`, `exp`, optional `nbf`, optional `aud`, and a strict
//! fail-closed subject/email allowlist. No token is logged or persisted.

use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine;
use ring::signature::{self, RsaPublicKeyComponents, UnparsedPublicKey};
use serde_json::Value;

use super::config::{has_allowlist, McpOAuthConfig};

const MAX_TOKEN_BYTES: usize = 16 * 1024;
const MAX_JWKS_KEYS: usize = 128;

/// One public key parsed from a JWKS document.
#[derive(Clone, Debug)]
pub struct Jwk {
    pub kid: Option<String>,
    pub alg: Option<String>,
    pub key: JwkKey,
}

#[derive(Clone, Debug)]
pub enum JwkKey {
    Rsa { n: Vec<u8>, e: Vec<u8> },
    EcP256 { x: [u8; 32], y: [u8; 32] },
}

/// One parsed JWT with its signing input still available for verification.
pub struct ParsedJwt {
    pub alg: String,
    pub kid: Option<String>,
    pub claims: Value,
    signing_input: String,
    signature: Vec<u8>,
}

/// Result of checking a parsed JWT against a JWKS key set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyOutcome {
    Valid,
    NoMatchingKey,
    InvalidSignature,
}

/// Decode one base64url field, accepting canonical unpadded or padded encodings.
fn decode_b64url(raw: &str) -> Result<Vec<u8>, String> {
    URL_SAFE_NO_PAD
        .decode(raw)
        .or_else(|_| URL_SAFE.decode(raw))
        .map_err(|_| "invalid base64url value".to_owned())
}

fn decode_json_part(raw: &str, label: &str) -> Result<Value, String> {
    let bytes = decode_b64url(raw)?;
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|_| format!("{label} is not valid JSON"))?;
    if !value.is_object() {
        return Err(format!("{label} must be a JSON object"));
    }
    Ok(value)
}

/// Parse a compact JWS without trusting any of its fields yet.
pub fn parse(token: &str) -> Result<ParsedJwt, String> {
    if token.is_empty() || token.len() > MAX_TOKEN_BYTES {
        return Err("token is empty or too large".to_owned());
    }
    let mut parts = token.split('.');
    let (Some(header_raw), Some(payload_raw), Some(sig), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err("token is not a three-part compact JWS".to_owned());
    };
    let header = decode_json_part(header_raw, "token header")?;
    let claims = decode_json_part(payload_raw, "token payload")?;
    let alg = header
        .get("alg")
        .and_then(Value::as_str)
        .ok_or_else(|| "token header has no string alg".to_owned())?;
    if !matches!(alg, "RS256" | "ES256") {
        return Err(format!("unsupported token alg {alg:?}"));
    }
    let kid = match header.get("kid") {
        None | Some(Value::Null) => None,
        Some(Value::String(kid)) => Some(kid.clone()),
        Some(_) => return Err("token header kid must be a string".to_owned()),
    };
    let signature = decode_b64url(sig)?;
    let signing_input = format!("{header_raw}.{payload_raw}");
    Ok(ParsedJwt {
        alg: alg.to_owned(),
        kid,
        claims,
        signing_input,
        signature,
    })
}

/// Parse a JWKS JSON document into supported public keys.
pub fn parse_jwks(value: &Value) -> Result<Vec<Jwk>, String> {
    let keys = value
        .get("keys")
        .and_then(Value::as_array)
        .ok_or_else(|| "JWKS document has no keys array".to_owned())?;
    let mut parsed = Vec::new();
    for key in keys.iter().take(MAX_JWKS_KEYS) {
        let Some(object) = key.as_object() else {
            continue;
        };
        if object
            .get("use")
            .and_then(Value::as_str)
            .is_some_and(|usage| usage != "sig")
        {
            continue;
        }
        let kid = object.get("kid").and_then(Value::as_str).map(str::to_owned);
        let alg = object.get("alg").and_then(Value::as_str).map(str::to_owned);
        let kty = object
            .get("kty")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let parsed_key = match kty {
            "RSA" => {
                let Some(n) = object.get("n").and_then(Value::as_str) else {
                    continue;
                };
                let Some(e) = object.get("e").and_then(Value::as_str) else {
                    continue;
                };
                match (decode_b64url(n), decode_b64url(e)) {
                    (Ok(n), Ok(e)) if !n.is_empty() && !e.is_empty() => Some(JwkKey::Rsa { n, e }),
                    _ => None,
                }
            }
            "EC" => {
                if object.get("crv").and_then(Value::as_str) != Some("P-256") {
                    continue;
                }
                let Some(x) = object.get("x").and_then(Value::as_str) else {
                    continue;
                };
                let Some(y) = object.get("y").and_then(Value::as_str) else {
                    continue;
                };
                let x = decode_b64url(x)
                    .ok()
                    .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok());
                let y = decode_b64url(y)
                    .ok()
                    .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok());
                match (x, y) {
                    (Some(x), Some(y)) => Some(JwkKey::EcP256 { x, y }),
                    _ => None,
                }
            }
            _ => continue,
        };
        if let Some(key) = parsed_key {
            parsed.push(Jwk { kid, alg, key });
        }
    }
    Ok(parsed)
}

/// Verify the token signature against the supplied keys.
pub fn verify_signature(jwt: &ParsedJwt, keys: &[Jwk]) -> VerifyOutcome {
    let mut candidates = 0usize;
    for key in keys {
        if jwt.kid.is_some() && key.kid != jwt.kid {
            continue;
        }
        if key.alg.as_deref().is_some_and(|alg| alg != jwt.alg) {
            continue;
        }
        let verified = match (&jwt.alg[..], &key.key) {
            ("RS256", JwkKey::Rsa { n, e }) => {
                candidates += 1;
                RsaPublicKeyComponents {
                    n: n.as_slice(),
                    e: e.as_slice(),
                }
                .verify(
                    &signature::RSA_PKCS1_2048_8192_SHA256,
                    jwt.signing_input.as_bytes(),
                    &jwt.signature,
                )
                .is_ok()
            }
            ("ES256", JwkKey::EcP256 { x, y }) => {
                candidates += 1;
                if jwt.signature.len() != 64 {
                    false
                } else {
                    let mut public_key = [0u8; 65];
                    public_key[0] = 0x04;
                    public_key[1..33].copy_from_slice(x);
                    public_key[33..65].copy_from_slice(y);
                    UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, &public_key)
                        .verify(jwt.signing_input.as_bytes(), &jwt.signature)
                        .is_ok()
                }
            }
            _ => false,
        };
        if verified {
            return VerifyOutcome::Valid;
        }
    }
    if candidates == 0 {
        VerifyOutcome::NoMatchingKey
    } else {
        VerifyOutcome::InvalidSignature
    }
}

/// The allowlisted identity a validated token represents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedSubject {
    pub subject: Option<String>,
    pub email: Option<String>,
    pub principal_id: String,
}

/// Validate issuer, time bounds, audience, and the fail-closed allowlist.
pub fn validate_claims(
    claims: &Value,
    config: &McpOAuthConfig,
    allowed_subjects: &[String],
    allowed_emails: &[String],
    now_secs: u64,
) -> Result<AuthenticatedSubject, String> {
    let issuer = claims
        .get("iss")
        .and_then(Value::as_str)
        .ok_or_else(|| "token has no string iss".to_owned())?;
    if issuer != config.issuer {
        return Err("token issuer does not match".to_owned());
    }
    let exp = claims
        .get("exp")
        .and_then(Value::as_u64)
        .ok_or_else(|| "token has no numeric exp".to_owned())?;
    if exp <= now_secs {
        return Err("token is expired".to_owned());
    }
    if let Some(nbf) = claims.get("nbf") {
        let nbf = nbf
            .as_u64()
            .ok_or_else(|| "token nbf is not numeric".to_owned())?;
        if nbf > now_secs {
            return Err("token is not yet valid".to_owned());
        }
    }
    // `audience` is optional in docs/architecture/storage.md. When it is unset, missing
    // `aud` is accepted. A blank configured value is rejected, matching startup parsing.
    if let Some(expected) = &config.audience {
        if expected.trim().is_empty() {
            return Err("configured audience is blank".to_owned());
        }
        let matches = match claims.get("aud") {
            Some(Value::String(value)) => value == expected,
            Some(Value::Array(values)) => values
                .iter()
                .any(|value| value.as_str() == Some(expected.as_str())),
            _ => false,
        };
        if !matches {
            return Err("token audience does not match".to_owned());
        }
    }
    if !has_allowlist(allowed_subjects, allowed_emails) {
        return Err("the OAuth allowlist is empty".to_owned());
    }
    let subject = claims.get("sub").and_then(Value::as_str).map(str::to_owned);
    let email = claims
        .get("email")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let allowed_subject = subject
        .as_deref()
        .is_some_and(|subject| allowed_subjects.iter().any(|allowed| allowed == subject));
    let email_verified = claims
        .get("email_verified")
        .and_then(Value::as_bool)
        .is_some_and(|verified| verified);
    let allowed_email = email_verified
        && email.as_deref().is_some_and(|email| {
            allowed_emails
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(email))
        });
    if !allowed_subject && !allowed_email {
        return Err("token subject is not allowlisted".to_owned());
    }
    let principal_id = if allowed_subject {
        format!("sub:{}", subject.as_deref().unwrap_or_default())
    } else {
        format!(
            "email:{}",
            email.as_deref().unwrap_or_default().to_ascii_lowercase()
        )
    };
    Ok(AuthenticatedSubject {
        subject,
        email,
        principal_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn oauth() -> McpOAuthConfig {
        McpOAuthConfig {
            issuer: "https://id.example.test".to_owned(),
            public_resource_url: "https://hub.example.test".to_owned(),
            audience: Some("myrlet-mcp".to_owned()),
            jwks_url: None,
            allowed_subjects: vec!["alice".to_owned()],
            allowed_emails: vec!["bob@example.test".to_owned()],
        }
    }

    #[test]
    fn claims_require_issuer_exp_audience_and_allowlist() {
        let config = oauth();
        let valid = json!({
            "iss": "https://id.example.test",
            "exp": 2_000,
            "aud": ["other", "myrlet-mcp"],
            "sub": "alice"
        });
        assert_eq!(
            validate_claims(
                &valid,
                &config,
                &config.allowed_subjects,
                &config.allowed_emails,
                1_000
            )
            .unwrap()
            .subject
            .as_deref(),
            Some("alice")
        );
        assert!(validate_claims(
            &valid,
            &config,
            &config.allowed_subjects,
            &config.allowed_emails,
            2_000
        )
        .is_err());
        let mut wrong_issuer = valid.clone();
        wrong_issuer["iss"] = json!("https://evil.example.test");
        assert!(validate_claims(
            &wrong_issuer,
            &config,
            &config.allowed_subjects,
            &config.allowed_emails,
            1_000
        )
        .is_err());
        let mut wrong_aud = valid.clone();
        wrong_aud["aud"] = json!("someone-else");
        assert!(validate_claims(
            &wrong_aud,
            &config,
            &config.allowed_subjects,
            &config.allowed_emails,
            1_000
        )
        .is_err());
        let mut unlisted = valid.clone();
        unlisted["sub"] = json!("mallory");
        assert!(validate_claims(
            &unlisted,
            &config,
            &config.allowed_subjects,
            &config.allowed_emails,
            1_000
        )
        .is_err());
        let by_email = json!({
            "iss": "https://id.example.test",
            "exp": 2_000,
            "aud": "myrlet-mcp",
            "sub": "someone",
            "email": "BOB@example.test",
            "email_verified": true
        });
        assert!(validate_claims(
            &by_email,
            &config,
            &config.allowed_subjects,
            &config.allowed_emails,
            1_000
        )
        .is_ok());
        let unverified_email = json!({
            "iss": "https://id.example.test",
            "exp": 2_000,
            "aud": "myrlet-mcp",
            "sub": "someone",
            "email": "BOB@example.test"
        });
        assert!(validate_claims(
            &unverified_email,
            &config,
            &config.allowed_subjects,
            &config.allowed_emails,
            1_000
        )
        .is_err());
        let explicitly_unverified = json!({
            "iss": "https://id.example.test",
            "exp": 2_000,
            "aud": "myrlet-mcp",
            "sub": "someone",
            "email": "BOB@example.test",
            "email_verified": false
        });
        assert!(validate_claims(
            &explicitly_unverified,
            &config,
            &config.allowed_subjects,
            &config.allowed_emails,
            1_000
        )
        .is_err());
        let empty = McpOAuthConfig {
            allowed_subjects: Vec::new(),
            allowed_emails: Vec::new(),
            ..config
        };
        assert!(validate_claims(
            &valid,
            &empty,
            &empty.allowed_subjects,
            &empty.allowed_emails,
            1_000
        )
        .is_err());
    }

    #[test]
    fn omitted_audience_does_not_require_an_aud_claim() {
        let mut config = oauth();
        config.audience = None;
        let no_aud = json!({
            "iss": "https://id.example.test",
            "exp": 2_000,
            "sub": "alice"
        });
        assert!(validate_claims(
            &no_aud,
            &config,
            &config.allowed_subjects,
            &config.allowed_emails,
            1_000
        )
        .is_ok());
        let mut blank = config.clone();
        blank.audience = Some(" ".to_owned());
        assert!(validate_claims(
            &no_aud,
            &blank,
            &config.allowed_subjects,
            &config.allowed_emails,
            1_000
        )
        .is_err());
    }

    #[test]
    fn verifies_an_rs256_token_against_an_rsa_jwk() {
        let jwks = json!({"keys": [{
            "kty": "RSA",
            "kid": "rsa1",
            "alg": "RS256",
            "n": "rCG9a7rAOlIr7aP8Ld1Qu__Q48qjUdm1S1HGUEjADa2RPP2KYeG-UKcKzYpA9RH4Al9Ph0ZCkmQ72GI8KN_RxwB0KdkLjCgPOXEkTQHbR3xCZn0MC6v1BhCy3ketuq21l79TqYeI2_g-SBwPxOUwXy1lJMLvnnV4SY87AHev1tRA4LoM2TNAOvwuiGRYXW4Ien7n0i8yFs72QO3e4o8-Tx8TkDEIw-1TDSvkY8WWusy3a7zqaSinoqcCJm0rFBsETygcNEt-bJSep7heKgt4ZCTo_9L6voyPsBQG4iUjAVu5mzhdx9RCYX2jYXOWCzBAUctTtuKzcpUWaC5xDcoaeQ",
            "e": "AQAB"
        }]});
        let keys = parse_jwks(&jwks).unwrap();
        let token = "eyJhbGciOiJSUzI1NiIsImtpZCI6InJzYTEifQ.eyJpc3MiOiJodHRwczovL2lkLmV4YW1wbGUudGVzdCIsImV4cCI6NDAwMDAwMDAwMCwiYXVkIjoibXlybGV0LW1jcCIsInN1YiI6ImFsaWNlIn0.oBNBc6hAhWnmOnTf6UbNNDCesHnBgdJ7SuWg0Km2UlM6r68bIxLL40-fwT_isspQVOfsXzpu1BVXTgbz23z6eAAqrAsYYnygDhI9Lnb7uNIXvjThasFS26598Sc0xjz-awGi0EHiUN32NkVc-LHqKzvMpROD5p0VWqo7BjTL2elrw4nZvQIWbGc50o4bjKcNyKQFvn3bNbdYMIs8XoY0YMFnytaEbp_yDYiHJWPrc4SoCEIOnpMX8FwMPAtfLQ_B9OsyqsMkhWkkrTRguMveBla8_nkFz042-50oN3jxAbw23PSr2wpUCJGIKdyfE_uFh0H6USOu52tHwFM35o5kcw";
        let parsed = parse(token).unwrap();
        assert_eq!(verify_signature(&parsed, &keys), VerifyOutcome::Valid);
        let claims = validate_claims(
            &parsed.claims,
            &oauth(),
            &oauth().allowed_subjects,
            &oauth().allowed_emails,
            1_000,
        )
        .unwrap();
        assert_eq!(claims.subject.as_deref(), Some("alice"));
    }

    #[test]
    fn parses_rsa_and_ec_jwks_and_rejects_unsupported_keys() {
        let jwks = json!({"keys": [
            {"kty": "RSA", "kid": "r1", "n": "AQAB", "e": "AQAB"},
            {"kty": "EC", "kid": "e1", "crv": "P-256", "x": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", "y": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"},
            {"kty": "oct", "kid": "s1", "k": "AQAB"},
            {"kty": "EC", "kid": "p384", "crv": "P-384", "x": "AQAB", "y": "AQAB"}
        ]});
        let keys = parse_jwks(&jwks).unwrap();
        assert_eq!(keys.len(), 2);
        assert!(matches!(keys[0].key, JwkKey::Rsa { .. }));
        assert!(matches!(keys[1].key, JwkKey::EcP256 { .. }));
    }
}
