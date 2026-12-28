//! Unauthenticated Hub health probe and local clock-skew diagnostics.

use std::path::Path;

use client::Client;

use super::super::Env;
use super::cli_message;
use crate::output::doctor::{CheckStatus, ClockCheck, DoctorCheck, HubCheck};

/// Warn when the local clock differs from the Hub `Date` header by more than one minute.
///
/// The HTTP `Date` header has one-second resolution, so this bound also absorbs normal
/// second-boundary quantization and network latency.
const CLOCK_SKEW_TOLERANCE_MS: i64 = 60_000;

/// One unauthenticated Hub health probe plus the clock comparison derived from its `Date`
/// header.
pub(crate) async fn hub_checks(env: &Env<'_>) -> (Option<String>, DoctorCheck, DoctorCheck) {
    let origin = match super::super::credential::configured_origin(env.hub_url) {
        Ok(origin) => origin,
        Err(error) => {
            let message = cli_message(error);
            return (
                None,
                DoctorCheck::hub(CheckStatus::Fail, message, HubCheck { latency_ms: None }),
                skipped_clock("Hub health probe did not run"),
            );
        }
    };
    let client = match Client::new_with_ca(&origin, "", env.hub_ca_file.map(Path::new)) {
        Ok(client) => client,
        Err(error) => {
            let message = super::super::client_error_message(&error);
            return (
                Some(origin),
                DoctorCheck::hub(CheckStatus::Fail, message, HubCheck { latency_ms: None }),
                skipped_clock("Hub health probe did not run"),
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
            let message = super::super::client_error_message(&error);
            (
                Some(origin),
                DoctorCheck::hub(CheckStatus::Fail, message, HubCheck { latency_ms: None }),
                skipped_clock("Hub health probe failed"),
            )
        }
    }
}

fn skipped_clock(detail: &str) -> DoctorCheck {
    DoctorCheck::clock(
        CheckStatus::Skipped,
        detail,
        ClockCheck {
            skew_ms: None,
            tolerance_ms: Some(CLOCK_SKEW_TOLERANCE_MS),
        },
    )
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
