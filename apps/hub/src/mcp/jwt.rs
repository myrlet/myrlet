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
    Ok(keys
        .iter()
        .filter_map(parse_jwk)
        .take(MAX_JWKS_KEYS)
        .collect())
}

fn parse_jwk(value: &Value) -> Option<Jwk> {
    let field = |name: &str| value.get(name)?.as_str();
    if field("use").is_some_and(|usage| usage != "sig") {
        return None;
    }
    let component = |name: &str| {
        decode_b64url(field(name)?)
            .ok()
            .filter(|bytes| !bytes.is_empty())
    };
    let key = match field("kty")? {
        "RSA" => JwkKey::Rsa {
            n: component("n")?,
            e: component("e")?,
        },
        "EC" if field("crv") == Some("P-256") => JwkKey::EcP256 {
            x: component("x")?.try_into().ok()?,
            y: component("y")?.try_into().ok()?,
        },
        _ => return None,
    };
    Some(Jwk {
        kid: field("kid").map(str::to_owned),
        alg: field("alg").map(str::to_owned),
        key,
    })
}

/// Verify the token signature against the supplied keys.
pub fn verify_signature(jwt: &ParsedJwt, keys: &[Jwk]) -> VerifyOutcome {
    let mut outcome = VerifyOutcome::NoMatchingKey;
    let input = jwt.signing_input.as_bytes();
    for key in keys {
        if jwt.kid.is_some() && key.kid != jwt.kid {
            continue;
        }
        if key.alg.as_deref().is_some_and(|alg| alg != jwt.alg) {
            continue;
        }
        let result = match (jwt.alg.as_str(), &key.key) {
            ("RS256", JwkKey::Rsa { n, e }) => RsaPublicKeyComponents { n, e }.verify(
                &signature::RSA_PKCS1_2048_8192_SHA256,
                input,
                &jwt.signature,
            ),
            ("ES256", JwkKey::EcP256 { x, y }) => {
                if jwt.signature.len() != 64 {
                    return VerifyOutcome::InvalidSignature;
                }
                let mut public_key = [0u8; 65];
                public_key[0] = 0x04;
                public_key[1..33].copy_from_slice(x);
                public_key[33..].copy_from_slice(y);
                UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, &public_key)
                    .verify(input, &jwt.signature)
            }
            _ => continue,
        };
        if result.is_ok() {
            return VerifyOutcome::Valid;
        }
        outcome = VerifyOutcome::InvalidSignature;
    }
    outcome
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
    let string = |name: &str| claims.get(name)?.as_str();
    let issuer = string("iss").ok_or_else(|| "token has no string iss".to_owned())?;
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
    let subject = string("sub").map(str::to_owned);
    let email = string("email").map(str::to_owned);
    let principal_id = match (&subject, &email) {
        (Some(sub), _) if allowed_subjects.contains(sub) => format!("sub:{sub}"),
        (_, Some(address))
            if claims.get("email_verified") == Some(&Value::Bool(true))
                && allowed_emails
                    .iter()
                    .any(|allowed| allowed.eq_ignore_ascii_case(address)) =>
        {
            format!("email:{}", address.to_ascii_lowercase())
        }
        _ => return Err("token subject is not allowlisted".to_owned()),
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

    fn validate(claims: &Value, config: &McpOAuthConfig) -> Result<AuthenticatedSubject, String> {
        validate_claims(
            claims,
            config,
            &config.allowed_subjects,
            &config.allowed_emails,
            1_000,
        )
    }

    #[test]
    fn claims_require_issuer_time_bounds_audience_and_effective_allowlist() {
        let config = oauth();
        let valid = json!({
            "iss": config.issuer, "exp": 2_000, "nbf": 1_000,
            "aud": ["other", "myrlet-mcp"], "sub": "alice"
        });
        assert_eq!(validate(&valid, &config).unwrap().principal_id, "sub:alice");
        for (field, value) in [
            ("iss", json!("https://evil.example.test")),
            ("exp", json!(1_000)),
            ("exp", json!("2000")),
            ("nbf", json!(1_001)),
            ("nbf", Value::Null),
            ("aud", json!("someone-else")),
            ("sub", json!("Alice")),
        ] {
            let mut invalid = valid.clone();
            invalid[field] = value;
            assert!(validate(&invalid, &config).is_err(), "{field}");
        }
        assert!(validate_claims(&valid, &config, &[], &[], 1_000).is_err());
    }

    #[test]
    fn subject_takes_precedence_over_verified_email() {
        let config = oauth();
        let mut claims = json!({
            "iss": config.issuer, "exp": 2_000, "aud": "myrlet-mcp",
            "sub": "alice", "email": "BOB@example.test", "email_verified": true
        });
        assert_eq!(
            validate(&claims, &config).unwrap().principal_id,
            "sub:alice"
        );
        claims["sub"] = json!("someone");
        assert_eq!(
            validate(&claims, &config).unwrap().principal_id,
            "email:bob@example.test"
        );
        claims.as_object_mut().unwrap().remove("email_verified");
        assert!(validate(&claims, &config).is_err());
        for value in [json!(false), json!("true")] {
            claims["email_verified"] = value;
            assert!(validate(&claims, &config).is_err());
        }
    }

    #[test]
    fn only_omitted_audience_allows_missing_aud() {
        let mut config = oauth();
        let claims = json!({"iss": config.issuer, "exp": 2_000, "sub": "alice"});
        assert!(validate(&claims, &config).is_err());
        config.audience = None;
        assert!(validate(&claims, &config).is_ok());
        config.audience = Some(" ".to_owned());
        assert!(validate(&claims, &config).is_err());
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
        let mut parsed = parse(token).unwrap();
        assert_eq!(verify_signature(&parsed, &keys), VerifyOutcome::Valid);
        let claims = validate(&parsed.claims, &oauth()).unwrap();
        assert_eq!(claims.subject.as_deref(), Some("alice"));

        parsed.signature.clear();
        assert_eq!(
            verify_signature(&parsed, &keys),
            VerifyOutcome::InvalidSignature
        );
        parsed.kid = Some("unknown".into());
        assert_eq!(
            verify_signature(&parsed, &keys),
            VerifyOutcome::NoMatchingKey
        );
    }

    #[test]
    fn parses_rsa_and_ec_jwks_and_rejects_unsupported_keys() {
        let jwks = json!({"keys": [
            {"kty": "RSA", "kid": "r1", "n": "AQAB", "e": "AQAB"},
            {"kty": "EC", "kid": "e1", "crv": "P-256", "x": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", "y": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"},
            {"kty": "RSA", "n": "", "e": "AQAB"},
            {"kty": "RSA", "use": "enc", "n": "AQAB", "e": "AQAB"},
            {"kty": "EC", "crv": "P-256", "x": "AQAB", "y": "AQAB"},
            {"kty": "oct", "kid": "s1", "k": "AQAB"},
            {"kty": "EC", "kid": "p384", "crv": "P-384", "x": "AQAB", "y": "AQAB"}
        ]});
        let keys = parse_jwks(&jwks).unwrap();
        assert_eq!(keys.len(), 2);
        assert!(matches!(keys[0].key, JwkKey::Rsa { .. }));
        assert!(matches!(keys[1].key, JwkKey::EcP256 { .. }));
    }

    #[test]
    fn jwks_filtering_happens_before_the_key_cap() {
        let unsupported = json!({"kty": "oct", "k": "AQAB"});
        let malformed = json!({"kty": "RSA", "n": "", "e": "AQAB"});
        let mut raw = (0..MAX_JWKS_KEYS)
            .map(|index| {
                if index % 2 == 0 {
                    unsupported.clone()
                } else {
                    malformed.clone()
                }
            })
            .collect::<Vec<_>>();
        raw.push(json!({"kty": "RSA", "n": "AQAB", "e": "AQAB"}));
        raw.push(json!({
            "kty": "EC",
            "crv": "P-256",
            "x": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            "y": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
        }));

        let keys = parse_jwks(&json!({"keys": raw})).unwrap();

        assert_eq!(keys.len(), 2);
        assert!(matches!(keys[0].key, JwkKey::Rsa { .. }));
        assert!(matches!(keys[1].key, JwkKey::EcP256 { .. }));
    }

    #[test]
    fn jwks_cap_limits_supported_keys_after_filtering() {
        let valid = json!({"kty": "RSA", "n": "AQAB", "e": "AQAB"});
        let keys = parse_jwks(&json!({"keys": vec![valid; MAX_JWKS_KEYS + 1]})).unwrap();
        assert_eq!(keys.len(), MAX_JWKS_KEYS);
    }
}
