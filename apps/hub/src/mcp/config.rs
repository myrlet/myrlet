//! `hub.yaml` `mcp` configuration: opt-in Remote MCP, safety mode, and OAuth settings.

use serde::Deserialize;
use url::Url;

use crate::error::ConfigError;
use protocol::{McpMode, RuntimeSettingsDefaults};

/// Resolved Remote MCP configuration. Disabled by default with zero HTTP surface.
#[derive(Clone, Debug, Default)]
pub struct McpConfig {
    pub enabled: bool,
    pub mode: McpMode,
    /// Accept an existing per-device Admin CLI bearer on `POST /mcp`.
    pub allow_admin_token: bool,
    pub oauth: Option<McpOAuthConfig>,
}

/// OAuth 2.1 Resource Server settings backed by an external OIDC/OAuth provider.
#[derive(Clone, Debug)]
pub struct McpOAuthConfig {
    /// Expected JWT `iss` and advertised authorization server.
    pub issuer: String,
    /// Protected resource URL used as RFC 9728 `resource` and the metadata URL base.
    pub public_resource_url: String,
    /// Optional expected JWT `aud`. Omitting it is the architecture contract in
    /// `docs/architecture/storage.md`: tokens are then accepted without `aud`. Configure it
    /// whenever the issuer is shared so tokens minted for another resource are rejected.
    /// A present but blank value is invalid.
    pub audience: Option<String>,
    /// Direct JWKS URL; when absent, OIDC discovery at the issuer supplies `jwks_uri`.
    pub jwks_url: Option<String>,
    /// Strict subject allowlist. Empty allowlists deny every token (fail-closed).
    pub allowed_subjects: Vec<String>,
    /// Strict email allowlist, matched case-insensitively.
    pub allowed_emails: Vec<String>,
}

impl McpConfig {
    /// Startup defaults for the runtime-overridable MCP settings.
    pub fn runtime_defaults(&self) -> RuntimeSettingsDefaults {
        let oauth = self.oauth.as_ref();
        RuntimeSettingsDefaults {
            archive_retention_days: None,
            mcp_mode: self.mode,
            mcp_allow_admin_token: self.allow_admin_token,
            mcp_oauth_allowed_subjects: oauth
                .map(|oauth| oauth.allowed_subjects.clone())
                .unwrap_or_default(),
            mcp_oauth_allowed_emails: oauth
                .map(|oauth| oauth.allowed_emails.clone())
                .unwrap_or_default(),
            mcp_oauth_configured: oauth.is_some(),
        }
    }
}

/// Whether any OAuth subject or email is allowlisted; empty is fail-closed.
pub(crate) fn has_allowlist(allowed_subjects: &[String], allowed_emails: &[String]) -> bool {
    !allowed_subjects.is_empty() || !allowed_emails.is_empty()
}

/// Recheck one stable OAuth principal identity against the supplied allowlists.
pub(crate) fn allows_principal(
    principal_id: &str,
    allowed_subjects: &[String],
    allowed_emails: &[String],
) -> bool {
    if let Some(subject) = principal_id.strip_prefix("sub:") {
        allowed_subjects.iter().any(|allowed| allowed == subject)
    } else if let Some(email) = principal_id.strip_prefix("email:") {
        allowed_emails
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(email))
    } else {
        false
    }
}

impl McpOAuthConfig {
    /// RFC 9728 protected-resource metadata URL advertised in `WWW-Authenticate`.
    pub fn metadata_url(&self) -> String {
        format!(
            "{}/.well-known/oauth-protected-resource",
            self.public_resource_url.trim_end_matches('/')
        )
    }

    /// Whether any subject or email is allowlisted; empty is fail-closed.
    pub fn has_allowlist(&self) -> bool {
        has_allowlist(&self.allowed_subjects, &self.allowed_emails)
    }

    /// Recheck one stable OAuth principal identity against the configured allowlist.
    pub fn allows_principal(&self, principal_id: &str) -> bool {
        allows_principal(principal_id, &self.allowed_subjects, &self.allowed_emails)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RawMcpConfig {
    enabled: Option<bool>,
    mode: Option<String>,
    allow_admin_token: Option<bool>,
    oauth: Option<RawMcpOAuth>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawMcpOAuth {
    issuer: String,
    public_resource_url: String,
    audience: Option<String>,
    jwks_url: Option<String>,
    #[serde(default)]
    allowed_subjects: Vec<String>,
    #[serde(default)]
    allowed_emails: Vec<String>,
}

pub(crate) fn parse(raw: Option<RawMcpConfig>) -> Result<McpConfig, ConfigError> {
    let Some(raw) = raw else {
        return Ok(McpConfig::default());
    };
    let mode = match raw.mode {
        Some(raw) => McpMode::parse(&raw)
            .ok_or_else(|| ConfigError::InvalidMcp(format!("unknown mcp.mode {raw:?}")))?,
        None => McpMode::default(),
    };
    let oauth = raw.oauth.map(parse_oauth).transpose()?;
    Ok(McpConfig {
        enabled: raw.enabled.unwrap_or(false),
        mode,
        allow_admin_token: raw.allow_admin_token.unwrap_or(false),
        oauth,
    })
}

fn parse_oauth(raw: RawMcpOAuth) -> Result<McpOAuthConfig, ConfigError> {
    // Issuer and jwksUrl are fetched. publicResourceUrl is only advertised.
    validate_fetch_url("mcp.oauth.issuer", &raw.issuer)?;
    validate_url("mcp.oauth.publicResourceUrl", &raw.public_resource_url)?;
    if let Some(jwks_url) = &raw.jwks_url {
        validate_fetch_url("mcp.oauth.jwksUrl", jwks_url)?;
    }
    if raw
        .audience
        .as_deref()
        .is_some_and(|value| value.trim().is_empty())
    {
        return Err(ConfigError::InvalidMcp(
            "mcp.oauth.audience must not be blank".to_owned(),
        ));
    }
    validate_allowlist("mcp.oauth.allowedSubjects", &raw.allowed_subjects)?;
    validate_allowlist("mcp.oauth.allowedEmails", &raw.allowed_emails)?;
    Ok(McpOAuthConfig {
        issuer: raw.issuer,
        public_resource_url: raw.public_resource_url,
        audience: raw.audience,
        jwks_url: raw.jwks_url,
        allowed_subjects: raw.allowed_subjects,
        allowed_emails: raw.allowed_emails,
    })
}

fn validate_url(field: &str, raw: &str) -> Result<(), ConfigError> {
    let parsed = Url::parse(raw)
        .map_err(|_| ConfigError::InvalidMcp(format!("{field} is not a valid URL")))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(ConfigError::InvalidMcp(format!(
            "{field} must be an absolute http(s) URL with a host"
        )));
    }
    Ok(())
}

/// Absolute http(s) URL whose IP literal, when present, is safe to fetch.
fn validate_fetch_url(field: &str, raw: &str) -> Result<(), ConfigError> {
    validate_url(field, raw)?;
    let parsed = Url::parse(raw).expect("validate_url accepted this URL");
    let ip = match parsed.host() {
        Some(url::Host::Ipv4(ip)) => std::net::IpAddr::V4(ip),
        Some(url::Host::Ipv6(ip)) => std::net::IpAddr::V6(ip),
        _ => return Ok(()),
    };
    let host = parsed
        .host()
        .expect("validate_url requires an absolute URL with a host");
    if allows_jwks_fetch_ip(parsed.scheme(), &host, ip) {
        return Ok(());
    }
    Err(ConfigError::InvalidMcp(format!(
        "{field} must use a public address; http loopback is the only local exception"
    )))
}

/// Whether a JWKS or OIDC discovery connection to `host` may use `ip`.
///
/// Public addresses reuse MCP callback pinning (`is_public_ip`). A loopback answer is
/// allowed only for `http` when `host` itself is an explicit loopback literal
/// (`127.0.0.0/8` or `::1`) or `localhost`, so local IdP fixtures keep working.
/// An arbitrary hostname that resolves to loopback, private, or link-local is refused.
/// Hostnames are checked after DNS at fetch time.
pub(crate) fn allows_jwks_fetch_ip(
    scheme: &str,
    host: &url::Host<&str>,
    ip: std::net::IpAddr,
) -> bool {
    super::events::callback::is_public_ip(ip)
        || (scheme == "http" && ip.is_loopback() && host_permits_loopback(host))
}

/// `localhost` and loopback IP literals are the only hosts that may receive loopback answers.
fn host_permits_loopback(host: &url::Host<&str>) -> bool {
    match host {
        url::Host::Ipv4(ip) => ip.is_loopback(),
        url::Host::Ipv6(ip) => ip.is_loopback(),
        url::Host::Domain(domain) => domain.eq_ignore_ascii_case("localhost"),
    }
}

fn validate_allowlist(field: &str, values: &[String]) -> Result<(), ConfigError> {
    if values.iter().any(|value| value.trim().is_empty()) {
        return Err(ConfigError::InvalidMcp(format!(
            "{field} must not contain blank entries"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::net::IpAddr;

    use super::*;

    fn oauth(issuer: &str, jwks_url: Option<&str>) -> RawMcpOAuth {
        RawMcpOAuth {
            issuer: issuer.to_owned(),
            public_resource_url: "https://hub.example.test".to_owned(),
            audience: None,
            jwks_url: jwks_url.map(str::to_owned),
            allowed_subjects: Vec::new(),
            allowed_emails: Vec::new(),
        }
    }

    #[test]
    fn omitted_audience_stays_optional_and_blank_audience_is_rejected() {
        let parsed = parse_oauth(oauth("https://id.example.test", None)).unwrap();
        assert!(parsed.audience.is_none());
        let mut blank = oauth("https://id.example.test", None);
        blank.audience = Some("  ".to_owned());
        assert!(parse_oauth(blank).is_err());
    }

    #[test]
    fn fetch_urls_allow_public_and_http_loopback_only() {
        assert!(parse_oauth(oauth("https://1.1.1.1", Some("https://1.1.1.1/jwks.json"))).is_ok());
        assert!(parse_oauth(oauth(
            "http://127.0.0.1:9",
            Some("http://127.0.0.1:9/jwks.json")
        ))
        .is_ok());
        assert!(parse_oauth(oauth("http://[::1]", None)).is_ok());
        for (issuer, jwks) in [
            ("https://127.0.0.1", Some("https://127.0.0.1/jwks.json")),
            ("https://[::1]", None),
            ("http://10.0.0.1", None),
            (
                "https://id.example.test",
                Some("http://169.254.169.254/latest"),
            ),
            (
                "https://[2606:4700:4700::1111]",
                Some("http://192.168.1.1/jwks.json"),
            ),
        ] {
            assert!(
                parse_oauth(oauth(issuer, jwks)).is_err(),
                "{issuer} {jwks:?} must be rejected"
            );
        }
        let public = url::Host::Domain("example.test");
        let loopback_v4 = url::Host::Ipv4("127.0.0.1".parse().unwrap());
        let loopback_v6 = url::Host::Ipv6("::1".parse().unwrap());
        let localhost = url::Host::Domain("localhost");
        let attacker = url::Host::Domain("evil.example");
        assert!(allows_jwks_fetch_ip(
            "https",
            &public,
            "1.1.1.1".parse::<IpAddr>().unwrap()
        ));
        assert!(allows_jwks_fetch_ip(
            "http",
            &loopback_v4,
            "127.0.0.1".parse::<IpAddr>().unwrap()
        ));
        assert!(allows_jwks_fetch_ip(
            "http",
            &loopback_v6,
            "::1".parse::<IpAddr>().unwrap()
        ));
        assert!(allows_jwks_fetch_ip(
            "http",
            &url::Host::Ipv4("127.8.9.1".parse().unwrap()),
            "127.8.9.1".parse::<IpAddr>().unwrap()
        ));
        assert!(allows_jwks_fetch_ip(
            "http",
            &localhost,
            "127.0.0.1".parse::<IpAddr>().unwrap()
        ));
        assert!(allows_jwks_fetch_ip(
            "http",
            &url::Host::Domain("LocalHost"),
            "::1".parse::<IpAddr>().unwrap()
        ));
        assert!(!allows_jwks_fetch_ip(
            "https",
            &loopback_v4,
            "127.0.0.1".parse::<IpAddr>().unwrap()
        ));
        assert!(!allows_jwks_fetch_ip(
            "https",
            &localhost,
            "127.0.0.1".parse::<IpAddr>().unwrap()
        ));
        assert!(!allows_jwks_fetch_ip(
            "http",
            &url::Host::Ipv4("10.1.2.3".parse().unwrap()),
            "10.1.2.3".parse::<IpAddr>().unwrap()
        ));
        // Arbitrary hostnames must not inherit the http loopback exception.
        for ip in [
            "127.0.0.1",
            "127.0.0.8",
            "::1",
            "10.1.2.3",
            "169.254.169.254",
        ] {
            assert!(
                !allows_jwks_fetch_ip("http", &attacker, ip.parse::<IpAddr>().unwrap()),
                "{ip} must be rejected for an arbitrary hostname"
            );
        }
    }
}
