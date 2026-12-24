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
    /// Optional expected JWT `aud`; strongly recommended for any shared IdP so tokens
    /// issued for another resource cannot be substituted.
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
    validate_url("mcp.oauth.issuer", &raw.issuer)?;
    validate_url("mcp.oauth.publicResourceUrl", &raw.public_resource_url)?;
    if let Some(jwks_url) = &raw.jwks_url {
        validate_url("mcp.oauth.jwksUrl", jwks_url)?;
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

fn validate_allowlist(field: &str, values: &[String]) -> Result<(), ConfigError> {
    if values.iter().any(|value| value.trim().is_empty()) {
        return Err(ConfigError::InvalidMcp(format!(
            "{field} must not contain blank entries"
        )));
    }
    Ok(())
}
