//! Attention watch, stats, Worker, and Role observation tools.

use serde::Deserialize;

use super::{cli_message, connect, hub, parse_space, text};
use crate::commands::Env;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct WatchAttentionArgs {
    space_id: Option<String>,
    timeout_seconds: Option<u64>,
}

pub(super) async fn watch_attention(
    env: &Env<'_>,
    args: Result<WatchAttentionArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let space = args.space_id.as_deref().map(parse_space).transpose()?;
    let timeout = args.timeout_seconds.unwrap_or(300);
    if !(1..=86_400).contains(&timeout) {
        return Err(format!(
            "timeout_seconds must be between 1 and 86400, got {timeout}"
        ));
    }
    let client = connect(env).await?;
    let decision = crate::commands::watch::watch_attention_decision(&client, space, Some(timeout))
        .await
        .map_err(cli_message)?;
    text(&decision)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EmptyArgs {}

pub(super) async fn stats(
    env: &Env<'_>,
    args: Result<EmptyArgs, String>,
) -> Result<String, String> {
    let _ = args?;
    let client = connect(env).await?;
    text(&hub(client.stats().await)?)
}

pub(super) async fn list_workers(
    env: &Env<'_>,
    args: Result<EmptyArgs, String>,
) -> Result<String, String> {
    let _ = args?;
    let client = connect(env).await?;
    text(&hub(client.list_workers().await)?)
}

pub(super) async fn list_roles(
    env: &Env<'_>,
    args: Result<EmptyArgs, String>,
) -> Result<String, String> {
    let _ = args?;
    let client = connect(env).await?;
    text(&hub(client.list_roles().await)?)
}
