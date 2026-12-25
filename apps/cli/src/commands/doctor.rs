//! Read-only local and Hub diagnostics (`myrlet doctor`).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use client::{normalize_http_url, validate_http_url, Client, ClientError, HubAdmin};
use execution::WorkerConfig;
use protocol::{load_worker_credentials, ApiCredentialTier, MyrletHome};
use serde_json::Value;

use super::credential::{CredentialMode, SelectedCredential};
use super::Env;
use crate::output::doctor::{
    AuthCheck, CheckStatus, ClockCheck, DoctorCheck, DoctorReport, ExecutorCheck,
    HomePermissionsCheck, HubCheck, LocalDataCheck, PathCheck, RemoteMcpOAuthCheck,
    WorkerConfigCheck,
};
use crate::CliError;

/// Warn when the local clock differs from the Hub `Date` header by more than one minute.
///
/// The HTTP `Date` header has one-second resolution, so this bound also absorbs normal
/// second-boundary quantization and network latency.
const CLOCK_SKEW_TOLERANCE_MS: i64 = 60_000;

/// Warn when `hub.sqlite-wal` grows beyond this size.
const SQLITE_WAL_WARN_BYTES: u64 = 64 * 1024 * 1024;
/// Warn when the filesystem holding `MYRLET_HOME` has less than this much free space.
const LOW_DISK_FREE_BYTES: u64 = 512 * 1024 * 1024;
/// Also warn when less than this percentage of the filesystem remains available.
const LOW_DISK_FREE_PERCENT: u64 = 5;

const REMOTE_MCP_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const MCP_PROTECTED_RESOURCE_PATH: &str = "/.well-known/oauth-protected-resource";
const OIDC_DISCOVERY_PATH: &str = "/.well-known/openid-configuration";

pub(super) async fn execute<W: Write>(
    env: &Env<'_>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let (hub_url, hub_check, clock_check) = hub_checks(env).await;
    let remote_mcp_check = remote_mcp_oauth_check(env).await;
    let auth_check = auth_check(env).await;
    let (home_check, worker_config_check, local_data_check) = local_checks(env);
    let report = DoctorReport::new(
        hub_url,
        vec![
            auth_check,
            hub_check,
            clock_check,
            worker_config_check,
            home_check,
            local_data_check,
            remote_mcp_check,
        ],
    );
    crate::output::doctor::render(stdout, &report, json)
        .map_err(|error| CliError::Runtime(error.to_string()))
}

/// One unauthenticated Hub health probe plus the clock comparison derived from its `Date`
/// header.
async fn hub_checks(env: &Env<'_>) -> (Option<String>, DoctorCheck, DoctorCheck) {
    let origin = match super::credential::configured_origin(env.hub_url) {
        Ok(origin) => origin,
        Err(error) => {
            let message = cli_message(error);
            return (
                None,
                DoctorCheck::hub(
                    CheckStatus::Fail,
                    message.clone(),
                    HubCheck { latency_ms: None },
                ),
                DoctorCheck::clock(
                    CheckStatus::Skipped,
                    "Hub health probe did not run",
                    ClockCheck {
                        skew_ms: None,
                        tolerance_ms: Some(CLOCK_SKEW_TOLERANCE_MS),
                    },
                ),
            );
        }
    };
    let client = match Client::new_with_ca(&origin, "", env.hub_ca_file.map(Path::new)) {
        Ok(client) => client,
        Err(error) => {
            let message = super::client_error_message(&error);
            return (
                Some(origin),
                DoctorCheck::hub(CheckStatus::Fail, message, HubCheck { latency_ms: None }),
                DoctorCheck::clock(
                    CheckStatus::Skipped,
                    "Hub health probe did not run",
                    ClockCheck {
                        skew_ms: None,
                        tolerance_ms: Some(CLOCK_SKEW_TOLERANCE_MS),
                    },
                ),
            );
        }
    };
    let local_before_ms = protocol::now_ms();
    let probe = client.health_probe().await;
    let local_after_ms = protocol::now_ms();
    match probe {
        Ok(probe) => {
            let (status, detail) = if probe.status == "ok" {
                (
                    CheckStatus::Ok,
                    format!("Hub /v1/health returned ok in {} ms", probe.latency_ms),
                )
            } else {
                (
                    CheckStatus::Fail,
                    format!(
                        "Hub /v1/health returned status {:?} in {} ms",
                        probe.status, probe.latency_ms
                    ),
                )
            };
            (
                Some(origin),
                DoctorCheck::hub(
                    status,
                    detail,
                    HubCheck {
                        latency_ms: Some(probe.latency_ms),
                    },
                ),
                clock_check(probe.server_time_ms, local_before_ms, local_after_ms),
            )
        }
        Err(error) => {
            let message = super::client_error_message(&error);
            (
                Some(origin),
                DoctorCheck::hub(CheckStatus::Fail, message, HubCheck { latency_ms: None }),
                DoctorCheck::clock(
                    CheckStatus::Skipped,
                    "Hub health probe failed",
                    ClockCheck {
                        skew_ms: None,
                        tolerance_ms: Some(CLOCK_SKEW_TOLERANCE_MS),
                    },
                ),
            )
        }
    }
}

fn clock_check(
    server_time_ms: Option<i64>,
    local_before_ms: i64,
    local_after_ms: i64,
) -> DoctorCheck {
    let Some(server_time_ms) = server_time_ms else {
        return DoctorCheck::clock(
            CheckStatus::Warn,
            "Hub response did not include a parseable Date header; clock skew was not measured",
            ClockCheck {
                skew_ms: None,
                tolerance_ms: Some(CLOCK_SKEW_TOLERANCE_MS),
            },
        );
    };
    let local_midpoint_ms = local_before_ms + (local_after_ms - local_before_ms) / 2;
    let skew_ms = local_midpoint_ms.saturating_sub(server_time_ms);
    let status = if skew_ms.saturating_abs() <= CLOCK_SKEW_TOLERANCE_MS {
        CheckStatus::Ok
    } else {
        CheckStatus::Warn
    };
    let direction = if skew_ms >= 0 { "ahead of" } else { "behind" };
    let detail = format!(
        "local clock is {} ms {direction} the Hub Date header (±1 s precision)",
        skew_ms.saturating_abs()
    );
    DoctorCheck::clock(
        status,
        detail,
        ClockCheck {
            skew_ms: Some(skew_ms),
            tolerance_ms: Some(CLOCK_SKEW_TOLERANCE_MS),
        },
    )
}

/// Probe the Hub's RFC 9728 metadata and the issuer's OIDC discovery document with short,
/// bounded unauthenticated requests.
async fn remote_mcp_oauth_check(env: &Env<'_>) -> DoctorCheck {
    let origin = match super::credential::configured_origin(env.hub_url) {
        Ok(origin) => origin,
        Err(error) => {
            return DoctorCheck::remote_mcp_oauth(
                CheckStatus::Skipped,
                format!("Remote MCP OAuth probe skipped: {}", cli_message(error)),
                empty_remote_mcp_data(),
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
                    super::client_error_message(&error)
                ),
                empty_remote_mcp_data(),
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
                    super::client_error_message(&error)
                ),
                empty_remote_mcp_data(),
            );
        }
    };
    if probe.status == 404 {
        return DoctorCheck::remote_mcp_oauth(
            CheckStatus::Skipped,
            "Remote MCP OAuth metadata unavailable (Remote MCP or OAuth disabled)",
            RemoteMcpOAuthCheck {
                protected_resource_status: Some(probe.status),
                issuer: None,
                discovery_status: None,
                jwks_uri: None,
            },
        );
    }
    if probe.status != 200 {
        return DoctorCheck::remote_mcp_oauth(
            CheckStatus::Fail,
            format!("Remote MCP OAuth metadata returned HTTP {}", probe.status),
            RemoteMcpOAuthCheck {
                protected_resource_status: Some(probe.status),
                issuer: None,
                discovery_status: None,
                jwks_uri: None,
            },
        );
    }
    let issuer = match authorization_server(&probe.body) {
        Ok(issuer) => issuer,
        Err(reason) => {
            return DoctorCheck::remote_mcp_oauth(
                CheckStatus::Fail,
                format!("Remote MCP OAuth metadata is invalid: {reason}"),
                RemoteMcpOAuthCheck {
                    protected_resource_status: Some(probe.status),
                    issuer: None,
                    discovery_status: None,
                    jwks_uri: None,
                },
            );
        }
    };
    let issuer_client = match Client::new_with_ca(&issuer, "", ca_file) {
        Ok(client) => client,
        Err(_) => {
            return DoctorCheck::remote_mcp_oauth(
                CheckStatus::Fail,
                "Remote MCP OAuth metadata is invalid: authorization_servers contains an invalid HTTP(S) URL",
                RemoteMcpOAuthCheck {
                    protected_resource_status: Some(probe.status),
                    issuer: Some(issuer),
                    discovery_status: None,
                    jwks_uri: None,
                },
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
                    super::client_error_message(&error)
                ),
                RemoteMcpOAuthCheck {
                    protected_resource_status: Some(probe.status),
                    issuer: Some(issuer),
                    discovery_status: None,
                    jwks_uri: None,
                },
            );
        }
    };
    if discovery.status != 200 {
        return DoctorCheck::remote_mcp_oauth(
            CheckStatus::Fail,
            format!(
                "Remote MCP OAuth issuer discovery returned HTTP {}",
                discovery.status
            ),
            RemoteMcpOAuthCheck {
                protected_resource_status: Some(probe.status),
                issuer: Some(issuer),
                discovery_status: Some(discovery.status),
                jwks_uri: None,
            },
        );
    }
    let jwks_uri = match oidc_jwks_uri(&discovery.body, &issuer) {
        Ok(jwks_uri) => jwks_uri,
        Err(reason) => {
            return DoctorCheck::remote_mcp_oauth(
                CheckStatus::Fail,
                format!("Remote MCP OAuth issuer discovery is invalid: {reason}"),
                RemoteMcpOAuthCheck {
                    protected_resource_status: Some(probe.status),
                    issuer: Some(issuer),
                    discovery_status: Some(discovery.status),
                    jwks_uri: None,
                },
            );
        }
    };
    DoctorCheck::remote_mcp_oauth(
        CheckStatus::Ok,
        "Remote MCP OAuth metadata is reachable and OIDC discovery provides jwks_uri",
        RemoteMcpOAuthCheck {
            protected_resource_status: Some(probe.status),
            issuer: Some(issuer),
            discovery_status: Some(discovery.status),
            jwks_uri: Some(jwks_uri),
        },
    )
}

fn empty_remote_mcp_data() -> RemoteMcpOAuthCheck {
    RemoteMcpOAuthCheck {
        protected_resource_status: None,
        issuer: None,
        discovery_status: None,
        jwks_uri: None,
    }
}

fn authorization_server(body: &[u8]) -> Result<String, &'static str> {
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

fn oidc_jwks_uri(body: &[u8], expected_issuer: &str) -> Result<String, &'static str> {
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

/// Validate the selected credential with one read-only owner-gated Hub request.
///
/// A `200` proves an Admin or Owner credential, while `403` carries the server-confirmed
/// `currentTier` for a valid Worker credential; `401` means the credential was rejected.
async fn auth_check(env: &Env<'_>) -> DoctorCheck {
    let mode = match CredentialMode::parse(env.credential_mode) {
        Ok(mode) => mode,
        Err(error) => {
            return DoctorCheck::auth(
                CheckStatus::Fail,
                cli_message(error),
                AuthCheck {
                    source: "invalid".to_string(),
                    hub_origin: None,
                    credential_kind: None,
                    credential_id: None,
                    worker_id: None,
                    permission_tier: None,
                    valid: None,
                },
            );
        }
    };
    let origin = match super::credential::configured_origin(env.hub_url) {
        Ok(origin) => origin,
        Err(error) => {
            return DoctorCheck::auth(
                CheckStatus::Fail,
                cli_message(error),
                AuthCheck {
                    source: credential_source_hint(env, mode),
                    hub_origin: None,
                    credential_kind: None,
                    credential_id: None,
                    worker_id: None,
                    permission_tier: None,
                    valid: None,
                },
            );
        }
    };
    let selected = match super::credential::select(&env.source(), false).await {
        Ok(selected) => selected,
        Err(error) => {
            let source = credential_source_hint(env, mode);
            let message = cli_message(error);
            let (status, detail) = if source == "none" {
                (
                    CheckStatus::Warn,
                    format!("no credential configured: {message}"),
                )
            } else {
                (CheckStatus::Fail, message)
            };
            return DoctorCheck::auth(
                status,
                detail,
                AuthCheck {
                    source,
                    hub_origin: Some(origin),
                    credential_kind: None,
                    credential_id: None,
                    worker_id: None,
                    permission_tier: None,
                    valid: None,
                },
            );
        }
    };

    let (token, source, kind, credential_id, worker_id, known_tier) = match selected {
        SelectedCredential::Admin {
            token,
            credential_id,
            tier,
            ..
        } => {
            let source = if credential_id.is_some() {
                "credentials.json"
            } else {
                "MYRLET_ADMIN_TOKEN"
            };
            (token, source, "admin", credential_id, None, tier)
        }
        SelectedCredential::Worker { token } => {
            let worker_id = env.home.and_then(|home| {
                let home = super::credential::resolve_home(home).ok()?;
                load_worker_credentials(&home.worker_credentials(), &origin)
                    .ok()
                    .map(|worker| worker.worker_id.as_str().to_string())
            });
            (
                token,
                "worker/credentials.json",
                "worker",
                None,
                worker_id,
                None,
            )
        }
    };

    let (status, detail, permission_tier, valid) =
        match probe_credential(&origin, &token, env.hub_ca_file, kind, known_tier).await {
            CredentialProbe::Valid { tier } => (
                CheckStatus::Ok,
                format!("{kind} credential is valid (tier {tier})"),
                Some(tier),
                Some(true),
            ),
            CredentialProbe::Invalid(message) => (CheckStatus::Fail, message, None, Some(false)),
            CredentialProbe::Unverified(message) => (
                CheckStatus::Warn,
                format!("could not verify credential with the Hub: {message}"),
                None,
                None,
            ),
        };
    DoctorCheck::auth(
        status,
        detail,
        AuthCheck {
            source: source.to_string(),
            hub_origin: Some(origin),
            credential_kind: Some(kind.to_string()),
            credential_id,
            worker_id,
            permission_tier,
            valid,
        },
    )
}

enum CredentialProbe {
    Valid { tier: String },
    Invalid(String),
    Unverified(String),
}

async fn probe_credential(
    origin: &str,
    token: &str,
    ca_file: Option<&str>,
    kind: &str,
    known_tier: Option<ApiCredentialTier>,
) -> CredentialProbe {
    let client = match Client::new_with_ca(origin, token, ca_file.map(Path::new)) {
        Ok(client) => client,
        Err(error) => return CredentialProbe::Unverified(super::client_error_message(&error)),
    };
    match client.stats().await {
        Ok(_) => CredentialProbe::Valid {
            tier: if kind == "admin" {
                probe_api_tier(origin, token, ca_file, known_tier).await
            } else {
                "owner".to_string()
            },
        },
        Err(ClientError::Unauthorized(_)) => CredentialProbe::Invalid(
            "the Hub rejected the credential as missing, unknown, or revoked".to_string(),
        ),
        Err(ClientError::Http {
            status: 403,
            detail,
            ..
        }) => {
            if kind != "worker" {
                return CredentialProbe::Unverified(
                    "the Hub returned 403 Forbidden for an Admin credential".to_string(),
                );
            }
            let tier = detail.and_then(|detail| detail.current_tier.as_deref().map(str::to_owned));
            match tier.as_deref() {
                Some("worker") => CredentialProbe::Valid {
                    tier: "worker".to_string(),
                },
                _ => CredentialProbe::Unverified(
                    "the Hub returned 403 Forbidden without a worker-tier credential confirmation"
                        .to_string(),
                ),
            }
        }
        Err(error) => CredentialProbe::Unverified(super::client_error_message(&error)),
    }
}

/// Resolve the effective tier of a valid API/CLI credential. Stored credentials carry the
/// tier learned at login; an override token is probed against the read-only admin credential
/// listing, where a 403 names the caller's current tier.
async fn probe_api_tier(
    origin: &str,
    token: &str,
    ca_file: Option<&str>,
    known: Option<ApiCredentialTier>,
) -> String {
    if let Some(tier) = known {
        return tier.as_str().to_string();
    }
    let Ok(admin) = HubAdmin::new(origin, token, ca_file.map(Path::new)) else {
        return "admin".to_string();
    };
    match admin.list_credentials().await {
        Ok(list) => list
            .current_credential_id
            .as_deref()
            .and_then(|current| {
                list.credentials
                    .iter()
                    .find(|credential| credential.credential_id == current)
            })
            .map_or_else(
                || "admin".to_string(),
                |credential| credential.tier.as_str().to_string(),
            ),
        Err(ClientError::Http {
            status: 403,
            detail: Some(detail),
            ..
        }) => detail
            .current_tier
            .filter(|tier| matches!(tier.as_ref(), "admin" | "owner" | "readonly"))
            .map(|tier| tier.to_string())
            .unwrap_or_else(|| "admin".to_string()),
        Err(_) => "admin".to_string(),
    }
}

fn credential_source_hint(env: &Env<'_>, mode: CredentialMode) -> String {
    if mode == CredentialMode::Worker {
        return "worker/credentials.json".to_string();
    }
    if env.admin_token.is_some() {
        return "MYRLET_ADMIN_TOKEN".to_string();
    }
    if let Some(home) = env.home {
        if let Ok(home) = super::credential::resolve_home(home) {
            if path_exists(&home.admin_credentials()) {
                return "credentials.json".to_string();
            }
            if path_exists(&home.worker_credentials()) {
                return "worker/credentials.json".to_string();
            }
        }
    }
    "none".to_string()
}

fn local_checks(env: &Env<'_>) -> (DoctorCheck, DoctorCheck, DoctorCheck) {
    let Some(raw_home) = env.home else {
        return (
            DoctorCheck::home_permissions(
                CheckStatus::Skipped,
                "MYRLET_HOME is not set",
                HomePermissionsCheck {
                    path: None,
                    entries: Vec::new(),
                },
            ),
            DoctorCheck::worker_config(
                CheckStatus::Skipped,
                "MYRLET_HOME is not set",
                WorkerConfigCheck {
                    present: false,
                    path: None,
                    executors: Vec::new(),
                },
            ),
            DoctorCheck::local_data(
                CheckStatus::Skipped,
                "MYRLET_HOME is not set",
                empty_local_data(),
            ),
        );
    };
    let home = match super::credential::resolve_home(raw_home) {
        Ok(home) => home,
        Err(error) => {
            let message = cli_message(error);
            return (
                DoctorCheck::home_permissions(
                    CheckStatus::Fail,
                    message.clone(),
                    HomePermissionsCheck {
                        path: Some(raw_home.to_string()),
                        entries: Vec::new(),
                    },
                ),
                DoctorCheck::worker_config(
                    CheckStatus::Skipped,
                    format!("MYRLET_HOME is invalid: {message}"),
                    WorkerConfigCheck {
                        present: false,
                        path: None,
                        executors: Vec::new(),
                    },
                ),
                DoctorCheck::local_data(
                    CheckStatus::Skipped,
                    format!("MYRLET_HOME is invalid: {message}"),
                    empty_local_data(),
                ),
            );
        }
    };
    (
        inspect_home(&home),
        inspect_worker_config(&home),
        inspect_local_data(&home),
    )
}

fn inspect_home(home: &MyrletHome) -> DoctorCheck {
    let mut entries = Vec::new();
    entries.push(inspect_path(home.root(), "dir", "0700", true));
    for (path, kind, expected) in [
        (home.worker_dir(), "dir", "0700"),
        (home.worker_tasks_dir(), "dir", "0700"),
        (home.admin_credentials(), "file", "0600"),
        (home.worker_credentials(), "file", "0600"),
        (home.worker_config(), "file", "0600"),
    ] {
        if let Some(entry) = inspect_optional_path(&path, kind, expected) {
            entries.push(entry);
        }
    }
    let status = entries
        .iter()
        .fold(CheckStatus::Ok, |status, entry| status.worst(entry.status));
    let detail = match status {
        CheckStatus::Ok => "all present paths are owner-only".to_string(),
        CheckStatus::Warn => "one or more paths are accessible by group or others".to_string(),
        CheckStatus::Fail => {
            "one or more managed paths failed the ownership, type, or mode check".to_string()
        }
        CheckStatus::Skipped => "no paths inspected".to_string(),
    };
    DoctorCheck::home_permissions(
        status,
        detail,
        HomePermissionsCheck {
            path: Some(home.root().display().to_string()),
            entries,
        },
    )
}

fn inspect_local_data(home: &MyrletHome) -> DoctorCheck {
    let home_path = home.root().display().to_string();
    let hub_dir = home
        .hub_database()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| home.root().join("hub"));
    let hub_data = match directory_size(&hub_dir) {
        Ok(size) => size,
        Err(reason) => return failed_local_data(home_path, reason),
    };
    let worker_data = match directory_size(&home.worker_tasks_dir()) {
        Ok(size) => size,
        Err(reason) => return failed_local_data(home_path, reason),
    };
    let database_path = home.hub_database();
    let database_bytes = match file_size_if_present(&database_path) {
        Ok(size) => size,
        Err(reason) => return failed_local_data(home_path, reason),
    };
    let wal_bytes = if database_bytes.is_some() {
        match file_size_if_present(&sidecar_path(&database_path, "-wal")) {
            Ok(size) => Some(size.unwrap_or(0)),
            Err(reason) => return failed_local_data(home_path, reason),
        }
    } else {
        None
    };
    let data_bytes = hub_data
        .unwrap_or(0)
        .saturating_add(worker_data.unwrap_or(0));
    if database_bytes.is_none() && data_bytes == 0 {
        return DoctorCheck::local_data(
            CheckStatus::Skipped,
            "no local Hub database or Worker task data under MYRLET_HOME",
            LocalDataCheck {
                path: Some(home_path),
                hub_data_bytes: hub_data,
                worker_data_bytes: worker_data,
                data_bytes: None,
                database_bytes: None,
                wal_bytes: None,
                wal_threshold_bytes: None,
                free_disk_bytes: None,
                total_disk_bytes: None,
            },
        );
    }

    let (total_disk_bytes, free_disk_bytes) = disk_capacity(home.root());
    let mut issues = Vec::new();
    if wal_bytes.is_some_and(wal_exceeds_threshold) {
        issues.push(format!(
            "SQLite WAL exceeds {} threshold",
            format_bytes(SQLITE_WAL_WARN_BYTES)
        ));
    }
    if disk_is_critically_low(free_disk_bytes, total_disk_bytes) {
        issues.push("free disk space is critically low".to_string());
    }
    let status = if issues.is_empty() {
        CheckStatus::Ok
    } else {
        CheckStatus::Warn
    };

    let mut breakdown = Vec::new();
    if let Some(bytes) = hub_data {
        breakdown.push(format!("Hub {}", format_bytes(bytes)));
    }
    if let Some(bytes) = worker_data {
        breakdown.push(format!("Worker {}", format_bytes(bytes)));
    }
    let breakdown = if breakdown.is_empty() {
        "no local data directories".to_string()
    } else {
        breakdown.join(", ")
    };
    let mut detail = format!("local data uses {} ({breakdown})", format_bytes(data_bytes));
    match database_bytes {
        Some(database_bytes) => detail.push_str(&format!(
            "; hub.sqlite is {}, WAL is {}",
            format_bytes(database_bytes),
            format_bytes(wal_bytes.unwrap_or(0))
        )),
        None => detail.push_str("; no local Hub database, so SQLite/WAL size was skipped"),
    }
    if let Some(free) = free_disk_bytes {
        match total_disk_bytes {
            Some(total) => detail.push_str(&format!(
                "; disk free is {} of {}",
                format_bytes(free),
                format_bytes(total)
            )),
            None => detail.push_str(&format!("; disk free is {}", format_bytes(free))),
        }
    }
    if !issues.is_empty() {
        detail.push_str(&format!("; {}", issues.join("; ")));
    }

    DoctorCheck::local_data(
        status,
        detail,
        LocalDataCheck {
            path: Some(home_path),
            hub_data_bytes: hub_data,
            worker_data_bytes: worker_data,
            data_bytes: Some(data_bytes),
            database_bytes,
            wal_bytes,
            wal_threshold_bytes: database_bytes.map(|_| SQLITE_WAL_WARN_BYTES),
            free_disk_bytes,
            total_disk_bytes,
        },
    )
}

fn empty_local_data() -> LocalDataCheck {
    LocalDataCheck {
        path: None,
        hub_data_bytes: None,
        worker_data_bytes: None,
        data_bytes: None,
        database_bytes: None,
        wal_bytes: None,
        wal_threshold_bytes: None,
        free_disk_bytes: None,
        total_disk_bytes: None,
    }
}

fn failed_local_data(home_path: String, detail: String) -> DoctorCheck {
    DoctorCheck::local_data(
        CheckStatus::Fail,
        detail,
        LocalDataCheck {
            path: Some(home_path),
            ..empty_local_data()
        },
    )
}

fn sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

fn directory_size(path: &Path) -> Result<Option<u64>, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("could not inspect {}: {error}", path.display())),
    };
    if metadata.file_type().is_symlink() {
        return Err(format!("refusing to traverse symlink {}", path.display()));
    }
    if metadata.is_file() {
        return Ok(Some(metadata.len()));
    }
    if !metadata.is_dir() {
        return Ok(Some(0));
    }

    let mut total = 0u64;
    let mut pending = vec![path.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let entries = fs::read_dir(&dir)
            .map_err(|error| format!("could not read {}: {error}", dir.display()))?;
        for entry in entries {
            let entry =
                entry.map_err(|error| format!("could not read {}: {error}", dir.display()))?;
            let child = entry.path();
            let metadata = fs::symlink_metadata(&child)
                .map_err(|error| format!("could not inspect {}: {error}", child.display()))?;
            if metadata.file_type().is_symlink() {
                return Err(format!("refusing to traverse symlink {}", child.display()));
            }
            if metadata.is_dir() {
                pending.push(child);
            } else if metadata.is_file() {
                total = total.saturating_add(metadata.len());
            }
        }
    }
    Ok(Some(total))
}

fn file_size_if_present(path: &Path) -> Result<Option<u64>, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(format!("refusing to inspect symlink {}", path.display()))
        }
        Ok(metadata) if metadata.is_file() => Ok(Some(metadata.len())),
        Ok(_) => Err(format!("{} is not a regular file", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("could not inspect {}: {error}", path.display())),
    }
}

fn wal_exceeds_threshold(wal_bytes: u64) -> bool {
    wal_bytes > SQLITE_WAL_WARN_BYTES
}

fn disk_is_critically_low(free_bytes: Option<u64>, total_bytes: Option<u64>) -> bool {
    let Some(free_bytes) = free_bytes else {
        return false;
    };
    if free_bytes < LOW_DISK_FREE_BYTES {
        return true;
    }
    total_bytes.is_some_and(|total_bytes| {
        total_bytes > 0
            && free_bytes.saturating_mul(100) < total_bytes.saturating_mul(LOW_DISK_FREE_PERCENT)
    })
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [(&str, u64); 4] = [
        ("TiB", 1 << 40),
        ("GiB", 1 << 30),
        ("MiB", 1 << 20),
        ("KiB", 1 << 10),
    ];
    for (unit, size) in UNITS {
        if bytes >= size {
            let value = bytes as f64 / size as f64;
            return if value >= 10.0 {
                format!("{value:.0} {unit}")
            } else {
                format!("{value:.1} {unit}")
            };
        }
    }
    format!("{bytes} B")
}

#[cfg(target_os = "linux")]
fn disk_capacity(path: &Path) -> (Option<u64>, Option<u64>) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return (None, None);
    };
    // SAFETY: `statvfs` initializes the structure on success; the pointer is valid for the call.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `path` is NUL-terminated and `stat` is valid for writes during the call.
    if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
        return (None, None);
    }
    let block_size = stat.f_frsize as u64;
    (
        (stat.f_blocks as u64).checked_mul(block_size),
        (stat.f_bavail as u64).checked_mul(block_size),
    )
}

#[cfg(target_os = "macos")]
fn disk_capacity(path: &Path) -> (Option<u64>, Option<u64>) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return (None, None);
    };
    // SAFETY: the struct holds only integers and byte arrays, so all-zero bytes are valid.
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `path` is NUL-terminated and `stat` is valid for writes during the call.
    if unsafe { libc::statfs(path.as_ptr(), &mut stat) } != 0 {
        return (None, None);
    }
    let block_size = u64::from(stat.f_bsize);
    (
        stat.f_blocks.checked_mul(block_size),
        stat.f_bavail.checked_mul(block_size),
    )
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn disk_capacity(_path: &Path) -> (Option<u64>, Option<u64>) {
    (None, None)
}

/// Inspect an optional managed path, omitting only a genuinely absent file. Any other
/// metadata failure is surfaced as a failed entry instead of disappearing from the checklist.
fn inspect_optional_path(
    path: &Path,
    expected_kind: &str,
    expected_mode: &str,
) -> Option<PathCheck> {
    match fs::symlink_metadata(path) {
        Ok(_) => Some(inspect_path(path, expected_kind, expected_mode, false)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => Some(inspect_path(path, expected_kind, expected_mode, false)),
    }
}

fn inspect_path(path: &Path, expected_kind: &str, expected_mode: &str, is_root: bool) -> PathCheck {
    let shown = path.display().to_string();
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return PathCheck {
                path: shown,
                kind: expected_kind.to_string(),
                present: false,
                mode: None,
                expected_mode: Some(expected_mode.to_string()),
                status: if is_root {
                    CheckStatus::Warn
                } else {
                    CheckStatus::Ok
                },
                detail: Some("path does not exist".to_string()),
            };
        }
        Err(error) => {
            return PathCheck {
                path: shown,
                kind: expected_kind.to_string(),
                present: true,
                mode: None,
                expected_mode: Some(expected_mode.to_string()),
                status: CheckStatus::Fail,
                detail: Some(format!("could not inspect: {error}")),
            };
        }
    };
    if metadata.file_type().is_symlink() {
        return PathCheck {
            path: shown,
            kind: expected_kind.to_string(),
            present: true,
            mode: None,
            expected_mode: Some(expected_mode.to_string()),
            status: CheckStatus::Fail,
            detail: Some("path is a symlink".to_string()),
        };
    }
    let kind_ok = if expected_kind == "dir" {
        metadata.is_dir()
    } else {
        metadata.is_file()
    };
    if !kind_ok {
        return PathCheck {
            path: shown,
            kind: expected_kind.to_string(),
            present: true,
            mode: unix_mode(&metadata).map(format_mode),
            expected_mode: Some(expected_mode.to_string()),
            status: CheckStatus::Fail,
            detail: Some(format!("expected a {expected_kind}")),
        };
    }
    let mode = unix_mode(&metadata);
    let permissive = mode.is_some_and(|mode| mode & 0o077 != 0);
    let owner_mismatch = !unix_owner_matches(&metadata);
    let status = if owner_mismatch {
        CheckStatus::Fail
    } else if permissive {
        if is_root {
            CheckStatus::Warn
        } else {
            CheckStatus::Fail
        }
    } else {
        CheckStatus::Ok
    };
    let mut issues = Vec::new();
    if owner_mismatch {
        issues.push(format!(
            "owned by uid {} instead of uid {}",
            unix_owner_uid(&metadata),
            current_effective_uid()
        ));
    }
    if permissive {
        issues.push("accessible by group or others".to_string());
    }
    PathCheck {
        path: shown,
        kind: expected_kind.to_string(),
        present: true,
        mode: mode.map(format_mode),
        expected_mode: Some(expected_mode.to_string()),
        status,
        detail: (!issues.is_empty()).then(|| issues.join("; ")),
    }
}

fn inspect_worker_config(home: &MyrletHome) -> DoctorCheck {
    let path = home.worker_config();
    let shown = path.display().to_string();
    if let Err(error) = fs::symlink_metadata(&path) {
        if error.kind() != std::io::ErrorKind::NotFound {
            return DoctorCheck::worker_config(
                CheckStatus::Fail,
                format!("could not inspect worker.yaml: {error}"),
                WorkerConfigCheck {
                    present: true,
                    path: Some(shown),
                    executors: Vec::new(),
                },
            );
        }
        return DoctorCheck::worker_config(
            CheckStatus::Skipped,
            "worker.yaml is not present",
            WorkerConfigCheck {
                present: false,
                path: Some(shown),
                executors: Vec::new(),
            },
        );
    }
    match WorkerConfig::load(&path) {
        Ok(config) => {
            let executors: Vec<ExecutorCheck> = config
                .executors
                .iter()
                .map(|executor| {
                    let executable = executor
                        .path
                        .clone()
                        .unwrap_or_else(|| executor.default_program());
                    let label = executor.label();
                    match executor.check_executable() {
                        Ok(()) => ExecutorCheck {
                            kind: executor.kind.as_str().to_string(),
                            name: executor.name.clone(),
                            executable: executable.display().to_string(),
                            status: CheckStatus::Ok,
                            detail: format!("{label} executable is available"),
                        },
                        Err(error) => ExecutorCheck {
                            kind: executor.kind.as_str().to_string(),
                            name: executor.name.clone(),
                            executable: executable.display().to_string(),
                            status: CheckStatus::Fail,
                            detail: error.to_string(),
                        },
                    }
                })
                .collect();
            let failures = executors
                .iter()
                .filter(|executor| executor.status == CheckStatus::Fail)
                .count();
            let (status, detail) = if failures == 0 {
                (
                    CheckStatus::Ok,
                    format!("worker.yaml is valid ({} executor(s))", executors.len()),
                )
            } else {
                (
                    CheckStatus::Fail,
                    format!("worker.yaml is valid but {failures} executor(s) are not executable"),
                )
            };
            DoctorCheck::worker_config(
                status,
                detail,
                WorkerConfigCheck {
                    present: true,
                    path: Some(shown),
                    executors,
                },
            )
        }
        Err(error) => DoctorCheck::worker_config(
            CheckStatus::Fail,
            error.to_string(),
            WorkerConfigCheck {
                present: true,
                path: Some(shown),
                executors: Vec::new(),
            },
        ),
    }
}

fn path_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

#[cfg(unix)]
fn unix_owner_uid(metadata: &fs::Metadata) -> u32 {
    use std::os::unix::fs::MetadataExt;
    metadata.uid()
}

#[cfg(not(unix))]
fn unix_owner_uid(_metadata: &fs::Metadata) -> u32 {
    0
}

#[cfg(unix)]
fn current_effective_uid() -> u32 {
    // SAFETY: `geteuid` is a thread-safe read-only libc query with no preconditions.
    unsafe { libc::geteuid() }
}

#[cfg(not(unix))]
fn current_effective_uid() -> u32 {
    0
}

#[cfg(unix)]
fn unix_owner_matches(metadata: &fs::Metadata) -> bool {
    owner_matches(unix_owner_uid(metadata), current_effective_uid())
}

#[cfg(not(unix))]
fn unix_owner_matches(_metadata: &fs::Metadata) -> bool {
    true
}

#[cfg(any(unix, test))]
fn owner_matches(owner_uid: u32, effective_uid: u32) -> bool {
    owner_uid == effective_uid
}

#[cfg(unix)]
fn unix_mode(metadata: &fs::Metadata) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    Some(metadata.permissions().mode() & 0o777)
}

#[cfg(not(unix))]
fn unix_mode(_metadata: &fs::Metadata) -> Option<u32> {
    None
}

fn format_mode(mode: u32) -> String {
    format!("{mode:04o}")
}

fn cli_message(error: CliError) -> String {
    match error {
        CliError::Usage(message) | CliError::Runtime(message) => message,
        CliError::Timeout => "operation timed out".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        authorization_server, directory_size, format_bytes, oidc_jwks_uri, owner_matches,
        wal_exceeds_threshold, LOW_DISK_FREE_BYTES, SQLITE_WAL_WARN_BYTES,
    };

    #[test]
    fn owner_mismatch_is_detected() {
        assert!(owner_matches(1000, 1000));
        assert!(!owner_matches(0, 1000));
    }

    #[test]
    fn wal_and_free_disk_thresholds_use_exact_boundaries() {
        assert!(!wal_exceeds_threshold(SQLITE_WAL_WARN_BYTES));
        assert!(wal_exceeds_threshold(SQLITE_WAL_WARN_BYTES + 1));

        assert!(super::disk_is_critically_low(
            Some(LOW_DISK_FREE_BYTES - 1),
            Some(LOW_DISK_FREE_BYTES * 20)
        ));
        assert!(!super::disk_is_critically_low(
            Some(LOW_DISK_FREE_BYTES),
            Some(LOW_DISK_FREE_BYTES * 20)
        ));
        assert!(super::disk_is_critically_low(
            Some(LOW_DISK_FREE_BYTES * 2),
            Some(LOW_DISK_FREE_BYTES * 100)
        ));
        assert!(!super::disk_is_critically_low(
            Some(LOW_DISK_FREE_BYTES * 5),
            Some(LOW_DISK_FREE_BYTES * 100)
        ));
        assert!(!super::disk_is_critically_low(None, Some(10_000)));
    }

    #[test]
    fn byte_sizes_are_compact_and_readable() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1023), "1023 B");
        assert_eq!(format_bytes(1024), "1.0 KiB");
        assert_eq!(format_bytes(64 * 1024 * 1024), "64 MiB");
        assert_eq!(format_bytes(512 * 1024 * 1024), "512 MiB");
    }

    #[test]
    fn protected_resource_metadata_preserves_the_declared_issuer() {
        assert_eq!(
            authorization_server(
                br#"{"authorization_servers":["https://id.example.test/tenant/","https://backup.example.test"]}"#
            ),
            Ok("https://id.example.test/tenant/".to_string())
        );
        for invalid in [
            b"not json".as_slice(),
            br#"{}"#.as_slice(),
            br#"{"authorization_servers":[]}"#.as_slice(),
            br#"{"authorization_servers":"https://id.example.test"}"#.as_slice(),
            br#"{"authorization_servers":[42]}"#.as_slice(),
            br#"{"authorization_servers":["ftp://id.example.test"]}"#.as_slice(),
            br#"{"authorization_servers":["https://user:pass@id.example.test"]}"#.as_slice(),
            br#"{"authorization_servers":["https://id.example.test?token=secret"]}"#.as_slice(),
        ] {
            assert!(authorization_server(invalid).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn oidc_discovery_requires_a_matching_issuer_and_valid_jwks_uri() {
        assert_eq!(
            oidc_jwks_uri(
                br#"{"issuer":"https://id.example.test","jwks_uri":"https://id.example.test/keys.json"}"#,
                "https://id.example.test",
            ),
            Ok("https://id.example.test/keys.json".to_string())
        );
        assert_eq!(
            oidc_jwks_uri(
                br#"{"issuer":"https://id.example.test","jwks_uri":"https://id.example.test/keys.json?version=1"}"#,
                "https://id.example.test",
            ),
            Ok("https://id.example.test/keys.json?version=1".to_string())
        );
        assert_eq!(
            oidc_jwks_uri(
                br#"{"jwks_uri":"https://id.example.test/keys.json"}"#,
                "https://id.example.test",
            ),
            Err("issuer is missing")
        );
        assert_eq!(
            oidc_jwks_uri(
                br#"{"issuer":42,"jwks_uri":"https://id.example.test/keys.json"}"#,
                "https://id.example.test",
            ),
            Err("issuer is missing")
        );
        assert_eq!(
            oidc_jwks_uri(
                br#"{"issuer":"https://other.example.test","jwks_uri":"https://id.example.test/keys.json"}"#,
                "https://id.example.test",
            ),
            Err("issuer does not match authorization_servers")
        );
        assert_eq!(
            oidc_jwks_uri(
                br#"{"issuer":"https://id.example.test/","jwks_uri":"https://id.example.test/keys.json"}"#,
                "https://id.example.test",
            ),
            Err("issuer does not match authorization_servers")
        );
        for invalid in [
            b"not json".as_slice(),
            br#"{"issuer":"https://id.example.test"}"#.as_slice(),
            br#"{"issuer":"https://id.example.test","jwks_uri":""}"#.as_slice(),
            br#"{"issuer":"https://id.example.test","jwks_uri":42}"#.as_slice(),
            br#"{"issuer":"https://id.example.test","jwks_uri":"/keys.json"}"#.as_slice(),
            br#"{"issuer":"https://id.example.test","jwks_uri":"ftp://id.example.test/keys.json"}"#
                .as_slice(),
        ] {
            assert!(
                oidc_jwks_uri(invalid, "https://id.example.test").is_err(),
                "{invalid:?}"
            );
        }
    }

    #[test]
    fn directory_size_sums_nested_files_without_following_symlinks() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(directory.path().join("nested")).unwrap();
        std::fs::write(directory.path().join("one.bin"), [1, 2, 3]).unwrap();
        std::fs::write(directory.path().join("nested/two.bin"), [4, 5]).unwrap();
        assert_eq!(directory_size(directory.path()).unwrap(), Some(5));

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(
                directory.path().join("one.bin"),
                directory.path().join("link.bin"),
            )
            .unwrap();
            assert!(directory_size(directory.path()).is_err());
        }
    }
}
