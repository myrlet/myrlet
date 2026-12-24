//! Execution of Hub settings commands: capabilities, the Worker approval policy, and stats.

use std::io::Write;

use client::Client;

use super::{render, runtime};
use crate::args::UpdateCommand;
use crate::output;
use crate::CliError;

pub(super) async fn capabilities_list<W: Write>(
    client: &Client,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let list = client.list_capabilities().await.map_err(runtime)?;
    render(stdout, &list, json, |out| {
        output::capability_list(out, &list)
    })
}

pub(super) async fn capability_create<W: Write>(
    client: &Client,
    name: String,
    description: String,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let request = protocol::CreateCapabilityRequest { name, description };
    let response = client.create_capability(&request).await.map_err(runtime)?;
    render(stdout, &response, json, |out| {
        output::capability_added(out, &response)
    })
}

pub(super) async fn capability_delete<W: Write>(
    client: &Client,
    name: String,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let response = client.remove_capability(&name).await.map_err(runtime)?;
    render(stdout, &response, json, |out| {
        output::capability_removed(out, &response)
    })
}

pub(super) async fn policy_show<W: Write>(
    client: &Client,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let settings = client.security_trust().await.map_err(runtime)?;
    render(stdout, &settings, json, |out| {
        output::policy(out, &settings)
    })
}

pub(super) async fn policy_update<W: Write>(
    client: &Client,
    command: UpdateCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let UpdateCommand::Policy { auto_approve } = command else {
        return Err(CliError::Runtime(
            "internal error: non-policy update routed to policy execution".into(),
        ));
    };
    let request = protocol::UpdateSecurityTrustRequest {
        require_worker_approval: Some(!auto_approve),
    };
    let stored = client
        .update_security_trust(&request)
        .await
        .map_err(runtime)?;
    render(stdout, &stored, json, |out| output::policy(out, &stored))
}

pub(super) async fn settings_show<W: Write>(
    client: &Client,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let settings = client.runtime_settings().await.map_err(runtime)?;
    render(stdout, &settings, json, |out| {
        output::runtime_settings(out, &settings)
    })
}

pub(super) async fn settings_update<W: Write>(
    client: &Client,
    request: protocol::UpdateRuntimeSettingsRequest,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let settings = client
        .update_runtime_settings(&request)
        .await
        .map_err(runtime)?;
    render(stdout, &settings, json, |out| {
        output::runtime_settings(out, &settings)
    })
}

pub(super) async fn stats<W: Write>(
    client: &Client,
    usage: bool,
    space_id: Option<protocol::SpaceId>,
    since: Option<String>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    if usage {
        let analytics = client
            .stats_usage(space_id.as_ref(), since.as_deref())
            .await
            .map_err(runtime)?;
        render(stdout, &analytics, json, |out| {
            output::usage_stats(out, &analytics)
        })
    } else {
        let overview = client.stats().await.map_err(runtime)?;
        render(stdout, &overview, json, |out| output::stats(out, &overview))
    }
}
