//! Read-only local and Hub diagnostics (`myrlet doctor`).

use std::io::Write;

use super::Env;
use crate::output::doctor::DoctorReport;
use crate::CliError;

mod auth;
mod hub;
mod local;
mod paths;
mod remote_mcp;
mod storage;
mod worker_config;

#[cfg(test)]
mod unit_tests;

use auth::auth_check;
use hub::hub_checks;
use local::local_checks;
use remote_mcp::remote_mcp_oauth_check;

pub(super) async fn execute<W: Write>(
    env: &Env<'_>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let ((hub_url, hub_check, clock_check), remote_mcp_check, auth_check) = tokio::join!(
        hub_checks(env),
        remote_mcp_oauth_check(env),
        auth_check(env)
    );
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

fn cli_message(error: CliError) -> String {
    match error {
        CliError::Usage(message) | CliError::Runtime(message) => message,
        CliError::Timeout => "operation timed out".to_string(),
    }
}
