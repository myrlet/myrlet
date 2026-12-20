//! Cached OIDC discovery/JWKS retrieval and OAuth Bearer verification for Remote MCP.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures::StreamExt;
use serde_json::Value;
use tokio::sync::Mutex;

use super::config::McpOAuthConfig;
use super::jwt::{self, AuthenticatedSubject, Jwk, VerifyOutcome};

const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
const JWKS_TTL: Duration = Duration::from_secs(300);
const MAX_DISCOVERY_BODY_BYTES: usize = 256 * 1024;
const MAX_JWKS_BODY_BYTES: usize = 1024 * 1024;

#[derive(Clone)]
struct CachedJwks {
    keys: Vec<Jwk>,
    fetched_at: Instant,
}

/// Verifies OAuth JWT bearer tokens against the configured issuer and allowlist.
pub struct OAuthVerifier {
    config: McpOAuthConfig,
    client: reqwest::Client,
    cache: Mutex<Option<CachedJwks>>,
    refresh: Mutex<()>,
}

impl OAuthVerifier {
    pub fn new(config: McpOAuthConfig) -> Self {
        // Shared transport policy: verified TLS roots, no environment proxy, and redirects
        // are never followed, so a discovery/JWKS answer cannot bounce the Hub elsewhere.
        let client = http_transport::build_http_client(None, Some(FETCH_TIMEOUT))
            .expect("the shared HTTP transport client policy builds");
        Self {
            config,
            client,
            cache: Mutex::new(None),
            refresh: Mutex::new(()),
        }
    }

    /// Validate one bearer token and return its allowlisted identity.
    pub async fn verify(&self, token: &str) -> Result<AuthenticatedSubject, String> {
        let parsed = jwt::parse(token)?;
        let cached = self.current_keys().await?;
        let outcome = jwt::verify_signature(&parsed, &cached.keys);
        if outcome != VerifyOutcome::Valid {
            // A missing key id can mean a rotated JWKS; retry once after a bounded refresh.
            if cached.fetched_at.elapsed() >= Duration::from_secs(1) {
                let refreshed = self.refresh_keys(cached.fetched_at).await?;
                if jwt::verify_signature(&parsed, &refreshed.keys) != VerifyOutcome::Valid {
                    return Err("token signature verification failed".to_owned());
                }
            } else {
                return Err("token signature verification failed".to_owned());
            }
        }
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "system clock is before the Unix epoch".to_owned())?
            .as_secs();
        jwt::validate_claims(&parsed.claims, &self.config, now_secs)
    }

    async fn current_keys(&self) -> Result<CachedJwks, String> {
        if let Some(cached) = self.cache.lock().await.as_ref() {
            if cached.fetched_at.elapsed() < JWKS_TTL {
                return Ok(cached.clone());
            }
        }
        self.fetch_and_cache().await
    }

    async fn refresh_keys(&self, previous: Instant) -> Result<CachedJwks, String> {
        let _guard = self.refresh.lock().await;
        if let Some(cached) = self.cache.lock().await.as_ref() {
            if cached.fetched_at > previous && cached.fetched_at.elapsed() < JWKS_TTL {
                return Ok(cached.clone());
            }
        }
        self.fetch_locked().await
    }

    async fn fetch_and_cache(&self) -> Result<CachedJwks, String> {
        let _guard = self.refresh.lock().await;
        if let Some(cached) = self.cache.lock().await.as_ref() {
            if cached.fetched_at.elapsed() < JWKS_TTL {
                return Ok(cached.clone());
            }
        }
        self.fetch_locked().await
    }

    /// Fetch discovery/JWKS. The caller holds the refresh lock.
    async fn fetch_locked(&self) -> Result<CachedJwks, String> {
        let jwks_uri = self.resolve_jwks_uri().await?;
        let document = self
            .fetch_json("JWKS", &jwks_uri, MAX_JWKS_BODY_BYTES)
            .await?;
        let keys = jwt::parse_jwks(&document)?;
        let cached = CachedJwks {
            keys,
            fetched_at: Instant::now(),
        };
        *self.cache.lock().await = Some(cached.clone());
        Ok(cached)
    }

    async fn resolve_jwks_uri(&self) -> Result<String, String> {
        if let Some(url) = &self.config.jwks_url {
            return Ok(url.clone());
        }
        let discovery_url = format!(
            "{}/.well-known/openid-configuration",
            self.config.issuer.trim_end_matches('/')
        );
        let document = self
            .fetch_json("OIDC discovery", &discovery_url, MAX_DISCOVERY_BODY_BYTES)
            .await?;
        let jwks_uri = document
            .get("jwks_uri")
            .and_then(Value::as_str)
            .ok_or_else(|| "OIDC discovery has no jwks_uri".to_owned())?;
        let parsed = url::Url::parse(jwks_uri)
            .map_err(|_| "OIDC discovery jwks_uri is not a valid URL".to_owned())?;
        if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
            return Err("OIDC discovery jwks_uri must be an absolute http(s) URL".to_owned());
        }
        Ok(jwks_uri.to_owned())
    }

    async fn fetch_json(&self, label: &str, url: &str, max_bytes: usize) -> Result<Value, String> {
        let response = self
            .client
            .get(url)
            .timeout(FETCH_TIMEOUT)
            .send()
            .await
            .map_err(|_| format!("{label} request failed"))?;
        if response.status().is_redirection() {
            return Err(format!("{label} redirect refused"));
        }
        if !response.status().is_success() {
            return Err(format!("{label} returned HTTP {}", response.status()));
        }
        let mut stream = response.bytes_stream();
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| format!("{label} response could not be read"))?;
            if bytes.len() + chunk.len() > max_bytes {
                return Err(format!("{label} response exceeds its size bound"));
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| format!("{label} response is not valid JSON"))
    }
}
