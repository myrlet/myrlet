//! Runtime settings update flags and `update settings` resolution.

use clap::builder::BoolishValueParser;
use clap::Args;
use protocol::{McpMode, RuntimeSettingUpdate};

use super::UpdateArgs;
use crate::args::locator::tokens;
use crate::args::{usage, UpdateCommand};
use crate::CliError;

/// Runtime settings update flags, flattened into `update settings`.
#[derive(Args)]
pub(crate) struct RuntimeSettingsUpdateArgs {
    /// Runtime settings: archive retention in days (positive)
    #[arg(
        long,
        value_name = "N",
        value_parser = clap::value_parser!(u64).range(1..),
        help_heading = "Runtime Settings",
        conflicts_with = "clear_archive_retention_days"
    )]
    archive_retention_days: Option<u64>,
    /// Runtime settings: clear the archive retention override back to the hub.yaml default
    #[arg(
        long,
        help_heading = "Runtime Settings",
        conflicts_with = "archive_retention_days"
    )]
    clear_archive_retention_days: bool,
    /// Remote MCP tool ceiling: read_only, light_actions or full; caller permissions still apply
    #[arg(
        long,
        value_name = "MODE",
        value_parser = tokens(&["read_only", "light_actions", "full"], McpMode::parse),
        help_heading = "Runtime Settings"
    )]
    mcp_mode: Option<McpMode>,
    /// Runtime settings: accept a per-device Admin CLI bearer on Remote MCP
    #[arg(
        long,
        value_name = "BOOL",
        value_parser = BoolishValueParser::new(),
        help_heading = "Runtime Settings"
    )]
    mcp_allow_admin_token: Option<bool>,
    /// Runtime settings: OAuth subject allowlist entry (repeatable, replaces the list)
    #[arg(
        long = "mcp-allowed-subject",
        value_name = "SUBJECT",
        help_heading = "Runtime Settings"
    )]
    mcp_allowed_subjects: Vec<String>,
    /// Runtime settings: OAuth email allowlist entry (repeatable, replaces the list)
    #[arg(
        long = "mcp-allowed-email",
        value_name = "EMAIL",
        help_heading = "Runtime Settings"
    )]
    mcp_allowed_emails: Vec<String>,
}

pub(crate) fn flags(args: &RuntimeSettingsUpdateArgs) -> [(&'static str, bool); 6] {
    [
        (
            "--archive-retention-days",
            args.archive_retention_days.is_some(),
        ),
        (
            "--clear-archive-retention-days",
            args.clear_archive_retention_days,
        ),
        ("--mcp-mode", args.mcp_mode.is_some()),
        (
            "--mcp-allow-admin-token",
            args.mcp_allow_admin_token.is_some(),
        ),
        (
            "--mcp-allowed-subject",
            !args.mcp_allowed_subjects.is_empty(),
        ),
        ("--mcp-allowed-email", !args.mcp_allowed_emails.is_empty()),
    ]
}

impl UpdateArgs {
    pub(crate) fn resolve_settings(self) -> Result<UpdateCommand, CliError> {
        let settings = self.settings;
        let mut request = protocol::UpdateRuntimeSettingsRequest::default();
        if let Some(days) = settings.archive_retention_days {
            request.archive_retention_days = RuntimeSettingUpdate::Set(days);
        } else if settings.clear_archive_retention_days {
            request.archive_retention_days = RuntimeSettingUpdate::Reset;
        }
        if let Some(mode) = settings.mcp_mode {
            request.mcp_mode = RuntimeSettingUpdate::Set(mode);
        }
        if let Some(allow) = settings.mcp_allow_admin_token {
            request.mcp_allow_admin_token = RuntimeSettingUpdate::Set(allow);
        }
        if !settings.mcp_allowed_subjects.is_empty() {
            request.mcp_oauth_allowed_subjects =
                RuntimeSettingUpdate::Set(settings.mcp_allowed_subjects);
        }
        if !settings.mcp_allowed_emails.is_empty() {
            request.mcp_oauth_allowed_emails =
                RuntimeSettingUpdate::Set(settings.mcp_allowed_emails);
        }
        if request.is_empty() {
            return Err(usage(
                "update settings requires at least one runtime setting flag",
            ));
        }
        Ok(UpdateCommand::Settings { request })
    }
}
