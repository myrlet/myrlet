//! Attention watch, stats, Worker, and Role observation tools.

use crate::commands::Env;
use protocol::{EmptyArgs, OwnerBriefArgs, WatchAttentionArgs};

use super::{cli_message, connect, hub, text};

pub(super) async fn watch_attention(
    env: &Env<'_>,
    args: Result<WatchAttentionArgs, String>,
) -> Result<String, String> {
    let (space, timeout, continuation) = args?.into_parts()?;
    if continuation.is_some() {
        return Err(
            "continuation is only supported by the Remote MCP myrlet_watch_attention tool"
                .to_owned(),
        );
    }
    let client = connect(env).await?;
    let decision = crate::commands::watch::watch_attention_decision(&client, space, Some(timeout))
        .await
        .map_err(cli_message)?;
    text(&decision)
}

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

pub(super) async fn owner_brief(
    env: &Env<'_>,
    args: Result<OwnerBriefArgs, String>,
) -> Result<String, String> {
    let (inbox_cursor, mentions_cursor) = args?.into_cursors()?;
    let inbox_cursor = inbox_cursor.map(|cursor| cursor.encode());
    let mentions_cursor = mentions_cursor.map(|cursor| cursor.encode());
    let client = connect(env).await?;
    text(&hub(client
        .owner_brief_with_cursors(inbox_cursor.as_deref(), mentions_cursor.as_deref())
        .await)?)
}
