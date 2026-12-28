//! Hub stats, Worker list, and Role list observation tools.

use protocol::{EmptyArgs, WorkerListResponse};

use super::super::{store, text};
use super::scan::worker_snapshots;
use crate::state::{now_ms, HubState};

pub(in crate::mcp::tools) async fn stats(
    state: &HubState,
    args: Result<EmptyArgs, String>,
) -> Result<String, String> {
    let _ = args?;
    let overview = store(state.store.stats(state.online_map(), now_ms()).await)?;
    text(&overview)
}

pub(in crate::mcp::tools) async fn list_workers(
    state: &HubState,
    args: Result<EmptyArgs, String>,
) -> Result<String, String> {
    let _ = args?;
    let workers = worker_snapshots(state).await?;
    text(&WorkerListResponse { workers })
}

pub(in crate::mcp::tools) async fn list_roles(
    state: &HubState,
    args: Result<EmptyArgs, String>,
) -> Result<String, String> {
    let _ = args?;
    let roles = store(state.store.list_roles().await)?;
    text(&roles)
}
