//! Human and `--json` rendering for `myrlet doctor`.

use std::io::{self, Write};

use serde::Serialize;

use super::{sanitize_terminal, to_json};

/// Outcome of one diagnostic check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckStatus {
    Ok,
    Warn,
    Fail,
    Skipped,
}

impl CheckStatus {
    fn rank(self) -> u8 {
        match self {
            Self::Skipped => 0,
            Self::Ok => 1,
            Self::Warn => 2,
            Self::Fail => 3,
        }
    }

    pub fn worst(self, other: Self) -> Self {
        if other.rank() > self.rank() {
            other
        } else {
            self
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Ok => "OK",
            Self::Warn => "WARN",
            Self::Fail => "FAIL",
            Self::Skipped => "SKIP",
        }
    }
}

/// The complete read-only diagnostics report.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DoctorReport {
    /// `true` when no check failed; warnings still leave `ok` true and appear in `status`.
    pub ok: bool,
    /// Worst status across all checks (`ok`, `warn`, `fail`, or `skipped`).
    pub status: CheckStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hub_url: Option<String>,
    pub checks: Vec<DoctorCheck>,
}

impl DoctorReport {
    pub fn new(hub_url: Option<String>, checks: Vec<DoctorCheck>) -> Self {
        let status = checks
            .iter()
            .map(|check| check.status)
            .reduce(CheckStatus::worst)
            .unwrap_or(CheckStatus::Skipped);
        Self {
            ok: status != CheckStatus::Fail,
            status,
            hub_url,
            checks,
        }
    }
}

/// One structured diagnostic check; `data` carries check-specific machine-readable fields
/// and never a credential or token value.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DoctorCheck {
    pub id: &'static str,
    pub status: CheckStatus,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<DoctorDetails>,
}

impl DoctorCheck {
    pub fn auth(status: CheckStatus, detail: impl Into<String>, data: AuthCheck) -> Self {
        Self {
            id: "auth",
            status,
            detail: detail.into(),
            data: Some(DoctorDetails::Auth(data)),
        }
    }

    pub fn hub(status: CheckStatus, detail: impl Into<String>, data: HubCheck) -> Self {
        Self {
            id: "hub",
            status,
            detail: detail.into(),
            data: Some(DoctorDetails::Hub(data)),
        }
    }

    pub fn clock(status: CheckStatus, detail: impl Into<String>, data: ClockCheck) -> Self {
        Self {
            id: "clock",
            status,
            detail: detail.into(),
            data: Some(DoctorDetails::Clock(data)),
        }
    }

    pub fn worker_config(
        status: CheckStatus,
        detail: impl Into<String>,
        data: WorkerConfigCheck,
    ) -> Self {
        Self {
            id: "worker-config",
            status,
            detail: detail.into(),
            data: Some(DoctorDetails::WorkerConfig(data)),
        }
    }

    pub fn home_permissions(
        status: CheckStatus,
        detail: impl Into<String>,
        data: HomePermissionsCheck,
    ) -> Self {
        Self {
            id: "home-permissions",
            status,
            detail: detail.into(),
            data: Some(DoctorDetails::HomePermissions(data)),
        }
    }

    pub fn local_data(
        status: CheckStatus,
        detail: impl Into<String>,
        data: LocalDataCheck,
    ) -> Self {
        Self {
            id: "local-data",
            status,
            detail: detail.into(),
            data: Some(DoctorDetails::LocalData(data)),
        }
    }

    pub fn remote_mcp_oauth(
        status: CheckStatus,
        detail: impl Into<String>,
        data: RemoteMcpOAuthCheck,
    ) -> Self {
        Self {
            id: "remote-mcp-oauth",
            status,
            detail: detail.into(),
            data: Some(DoctorDetails::RemoteMcpOAuth(data)),
        }
    }
}

/// Check-specific structured data.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum DoctorDetails {
    Auth(AuthCheck),
    Hub(HubCheck),
    Clock(ClockCheck),
    WorkerConfig(WorkerConfigCheck),
    HomePermissions(HomePermissionsCheck),
    LocalData(LocalDataCheck),
    RemoteMcpOAuth(RemoteMcpOAuthCheck),
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthCheck {
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hub_origin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credential_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credential_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worker_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_tier: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valid: Option<bool>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubCheck {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClockCheck {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skew_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tolerance_ms: Option<i64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerConfigCheck {
    pub present: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub executors: Vec<ExecutorCheck>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutorCheck {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub executable: String,
    pub status: CheckStatus,
    pub detail: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HomePermissionsCheck {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub entries: Vec<PathCheck>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PathCheck {
    pub path: String,
    pub kind: String,
    pub present: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_mode: Option<String>,
    pub status: CheckStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalDataCheck {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hub_data_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worker_data_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub database_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wal_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wal_threshold_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_disk_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_disk_bytes: Option<u64>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteMcpOAuthCheck {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protected_resource_status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issuer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discovery_status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jwks_uri: Option<String>,
}

/// Render the report as one JSON object or a compact human checklist.
pub fn render<W: Write>(out: &mut W, report: &DoctorReport, json: bool) -> io::Result<()> {
    if json {
        return to_json(out, report);
    }
    writeln!(out, "myrlet doctor")?;
    if let Some(hub_url) = &report.hub_url {
        writeln!(out, "Hub: {}", sanitize_terminal(hub_url))?;
    }
    for check in &report.checks {
        writeln!(
            out,
            "  [{}] {:<17} {}",
            check.status.label(),
            check.id,
            sanitize_terminal(&check.detail)
        )?;
        match &check.data {
            Some(DoctorDetails::WorkerConfig(data)) => {
                for executor in &data.executors {
                    let label = executor.name.as_deref().map_or_else(
                        || executor.kind.clone(),
                        |name| format!("{} ({name})", executor.kind),
                    );
                    writeln!(
                        out,
                        "         [{}] {label}: {}",
                        executor.status.label(),
                        sanitize_terminal(&executor.detail)
                    )?;
                }
            }
            Some(DoctorDetails::HomePermissions(data)) => {
                for entry in &data.entries {
                    let mut line = format!(
                        "         [{}] {}",
                        entry.status.label(),
                        sanitize_terminal(&entry.path)
                    );
                    if let Some(mode) = &entry.mode {
                        line.push_str(&format!(" mode {mode}"));
                    }
                    if let Some(expected) = &entry.expected_mode {
                        line.push_str(&format!(" (expected {expected})"));
                    }
                    if let Some(detail) = &entry.detail {
                        line.push_str(&format!(": {}", sanitize_terminal(detail)));
                    }
                    writeln!(out, "{line}")?;
                }
            }
            _ => {}
        }
    }
    let counts = report.checks.iter().fold((0, 0, 0, 0), |mut acc, check| {
        match check.status {
            CheckStatus::Ok => acc.0 += 1,
            CheckStatus::Warn => acc.1 += 1,
            CheckStatus::Fail => acc.2 += 1,
            CheckStatus::Skipped => acc.3 += 1,
        }
        acc
    });
    writeln!(
        out,
        "Status: {} ({} ok, {} warn, {} fail, {} skipped)",
        match report.status {
            CheckStatus::Ok => "ok",
            CheckStatus::Warn => "warn",
            CheckStatus::Fail => "fail",
            CheckStatus::Skipped => "skipped",
        },
        counts.0,
        counts.1,
        counts.2,
        counts.3
    )?;
    super::onboarding_tip(out)
}

#[cfg(test)]
mod tests {
    use super::{CheckStatus, DoctorCheck, DoctorReport, HubCheck};

    #[test]
    fn an_all_skipped_report_is_skipped_not_ok() {
        let report = DoctorReport::new(
            None,
            vec![DoctorCheck::hub(
                CheckStatus::Skipped,
                "not run",
                HubCheck { latency_ms: None },
            )],
        );
        assert_eq!(report.status, CheckStatus::Skipped);
        assert!(report.ok);

        let empty = DoctorReport::new(None, Vec::new());
        assert_eq!(empty.status, CheckStatus::Skipped);
        assert!(empty.ok);
    }
}
