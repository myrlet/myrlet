//! Unauthenticated Remote MCP OAuth metadata and OIDC discovery probing.

use std::path::Path;
use std::time::Duration;

use client::{normalize_http_url, validate_http_url, Client};
use serde_json::Value;

use super::super::Env;
use super::cli_message;
use crate::output::doctor::{CheckStatus, DoctorCheck, RemoteMcpOAuthCheck};

const REMOTE_MCP_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const MCP_PROTECTED_RESOURCE_PATH: &str = "/.well-known/oauth-protected-resource";
const OIDC_DISCOVERY_PATH: &str = "/.well-known/openid-configuration";

/// Probe the Hub's RFC 9728 metadata and the issuer's OIDC discovery document with short,
/// bounded unauthenticated requests.
pub(crate) async fn remote_mcp_oauth_check(env: &Env<'_>) -> DoctorCheck {
    let origin = match super::super::credential::configured_origin(env.hub_url) {
        Ok(origin) => origin,
        Err(error) => {
            return DoctorCheck::remote_mcp_oauth(
                CheckStatus::Skipped,
                format!("Remote MCP OAuth probe skipped: {}", cli_message(error)),
                RemoteMcpOAuthCheck::default(),
            );
        }
    };
    let ca_file = env.hub_ca_file.map(Path::new);
    let client = match Client::new_with_ca(&origin, "", ca_file) {
        Ok(client) => client,
        Err(error) => {
            return DoctorCheck::remote_mcp_oauth(
                CheckStatus::Fail,
                format!(
                    "could not prepare Remote MCP OAuth probe: {}",
                    super::super::client_error_message(&error)
                ),
                RemoteMcpOAuthCheck::default(),
            );
        }
    };
    let probe = match client
        .public_probe(MCP_PROTECTED_RESOURCE_PATH, REMOTE_MCP_PROBE_TIMEOUT)
        .await
    {
        Ok(probe) => probe,
        Err(error) => {
            return DoctorCheck::remote_mcp_oauth(
                CheckStatus::Fail,
                format!(
                    "Remote MCP OAuth metadata probe failed: {}",
                    super::super::client_error_message(&error)
                ),
                RemoteMcpOAuthCheck::default(),
            );
        }
    };
    let mut data = RemoteMcpOAuthCheck {
        protected_resource_status: Some(probe.status),
        ..RemoteMcpOAuthCheck::default()
    };
    if probe.status == 404 {
        return DoctorCheck::remote_mcp_oauth(
            CheckStatus::Skipped,
            "Remote MCP OAuth metadata unavailable (Remote MCP or OAuth disabled)",
            data,
        );
    }
    if probe.status != 200 {
        return DoctorCheck::remote_mcp_oauth(
            CheckStatus::Fail,
            format!("Remote MCP OAuth metadata returned HTTP {}", probe.status),
            data,
        );
    }
    let issuer: &str = match authorization_server(&probe.body) {
        Ok(issuer) => data.issuer.insert(issuer),
        Err(reason) => {
            return DoctorCheck::remote_mcp_oauth(
                CheckStatus::Fail,
                format!("Remote MCP OAuth metadata is invalid: {reason}"),
                data,
            );
        }
    };
    // The private Hub CA is not an issuer trust anchor in the Hub verifier either.
    let issuer_client = match Client::new_with_ca(issuer, "", None) {
        Ok(client) => client,
        Err(_) => {
            return DoctorCheck::remote_mcp_oauth(
                CheckStatus::Fail,
                "Remote MCP OAuth metadata is invalid: authorization_servers contains an invalid HTTP(S) URL",
                data,
            );
        }
    };
    let discovery = match issuer_client
        .public_probe(OIDC_DISCOVERY_PATH, REMOTE_MCP_PROBE_TIMEOUT)
        .await
    {
        Ok(discovery) => discovery,
        Err(error) => {
            return DoctorCheck::remote_mcp_oauth(
                CheckStatus::Fail,
                format!(
                    "Remote MCP OAuth issuer discovery failed: {}",
                    super::super::client_error_message(&error)
                ),
                data,
            );
        }
    };
    data.discovery_status = Some(discovery.status);
    if discovery.status != 200 {
        return DoctorCheck::remote_mcp_oauth(
            CheckStatus::Fail,
            format!(
                "Remote MCP OAuth issuer discovery returned HTTP {}",
                discovery.status
            ),
            data,
        );
    }
    match oidc_jwks_uri(&discovery.body, issuer) {
        Ok(jwks_uri) => data.jwks_uri = Some(jwks_uri),
        Err(reason) => {
            return DoctorCheck::remote_mcp_oauth(
                CheckStatus::Fail,
                format!("Remote MCP OAuth issuer discovery is invalid: {reason}"),
                data,
            );
        }
    }
    DoctorCheck::remote_mcp_oauth(
        CheckStatus::Ok,
        "Remote MCP OAuth metadata is reachable and OIDC discovery provides jwks_uri",
        data,
    )
}

pub(crate) fn authorization_server(body: &[u8]) -> Result<String, &'static str> {
    let document: Value = serde_json::from_slice(body)
        .map_err(|_| "the protected-resource document is not valid JSON")?;
    let servers = document
        .get("authorization_servers")
        .ok_or("authorization_servers is missing")?
        .as_array()
        .filter(|servers| !servers.is_empty())
        .ok_or("authorization_servers must be a non-empty array")?;
    let mut first = None;
    for server in servers {
        let raw = server
            .as_str()
            .ok_or("authorization_servers must contain only URL strings")?;
        normalize_http_url(raw)
            .map_err(|_| "authorization_servers contains an invalid HTTP(S) URL")?;
        if first.is_none() {
            first = Some(raw.to_string());
        }
    }
    first.ok_or("authorization_servers must be a non-empty array")
}

pub(crate) fn oidc_jwks_uri(body: &[u8], expected_issuer: &str) -> Result<String, &'static str> {
    let document: Value = serde_json::from_slice(body)
        .map_err(|_| "the OIDC discovery document is not valid JSON")?;
    let issuer = document
        .get("issuer")
        .and_then(Value::as_str)
        .ok_or("issuer is missing")?;
    if issuer != expected_issuer {
        return Err("issuer does not match authorization_servers");
    }
    let raw = document
        .get("jwks_uri")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or("jwks_uri is missing")?;
    validate_http_url(raw).map_err(|_| "jwks_uri is not an absolute HTTP(S) URL")
}
