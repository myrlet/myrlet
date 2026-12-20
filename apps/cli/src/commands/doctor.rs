//! Read-only local and Hub diagnostics (`myrlet doctor`).

use std::fs;
use std::io::Write;
use std::path::Path;

use client::{Client, ClientError};
use execution::WorkerConfig;
use protocol::{load_worker_credentials, MyrletHome};

use super::credential::{CredentialMode, SelectedCredential};
use super::Env;
use crate::output::doctor::{
    AuthCheck, CheckStatus, ClockCheck, DoctorCheck, DoctorReport, ExecutorCheck,
    HomePermissionsCheck, HubCheck, PathCheck, WorkerConfigCheck,
};
use crate::CliError;

/// Warn when the local clock differs from the Hub `Date` header by more than one minute.
///
/// The HTTP `Date` header has one-second resolution, so this bound also absorbs normal
/// second-boundary quantization and network latency.
const CLOCK_SKEW_TOLERANCE_MS: i64 = 60_000;

pub(super) async fn execute<W: Write>(
    env: &Env<'_>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let (hub_url, hub_check, clock_check) = hub_checks(env).await;
    let auth_check = auth_check(env).await;
    let (home_check, worker_config_check) = local_checks(env);
    let report = DoctorReport::new(
        hub_url,
        vec![
            auth_check,
            hub_check,
            clock_check,
            worker_config_check,
            home_check,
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

    let (token, source, kind, credential_id, worker_id) = match selected {
        SelectedCredential::Admin {
            token,
            credential_id,
            ..
        } => {
            let source = if credential_id.is_some() {
                "credentials.json"
            } else {
                "MYRLET_ADMIN_TOKEN"
            };
            (token, source, "admin", credential_id, None)
        }
        SelectedCredential::Worker { token } => {
            let worker_id = env.home.and_then(|home| {
                let home = super::credential::resolve_home(home).ok()?;
                load_worker_credentials(&home.worker_credentials(), &origin)
                    .ok()
                    .map(|worker| worker.worker_id.as_str().to_string())
            });
            (token, "worker/credentials.json", "worker", None, worker_id)
        }
    };

    let (status, detail, permission_tier, valid) =
        match probe_credential(&origin, &token, env.hub_ca_file, kind).await {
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
) -> CredentialProbe {
    let client = match Client::new_with_ca(origin, token, ca_file.map(Path::new)) {
        Ok(client) => client,
        Err(error) => return CredentialProbe::Unverified(super::client_error_message(&error)),
    };
    match client.stats().await {
        Ok(_) => CredentialProbe::Valid {
            tier: if kind == "admin" { "admin" } else { "owner" }.to_string(),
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

fn local_checks(env: &Env<'_>) -> (DoctorCheck, DoctorCheck) {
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
            );
        }
    };
    (inspect_home(&home), inspect_worker_config(&home))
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
    use super::owner_matches;

    #[test]
    fn owner_mismatch_is_detected() {
        assert!(owner_matches(1000, 1000));
        assert!(!owner_matches(0, 1000));
    }
}
