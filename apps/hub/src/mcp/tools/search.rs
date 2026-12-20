//! Full-text search MCP tool over Hub Tasks, Space Chat messages, and Documents.

use protocol::{SearchArgs, SearchArguments};
use store::search::SearchRequest as StoreSearchRequest;

use super::{store, text};
use crate::state::HubState;

pub(super) async fn search(
    state: &HubState,
    args: Result<SearchArgs, String>,
) -> Result<String, String> {
    let SearchArguments {
        query,
        space: space_id,
        kind,
        limit,
    } = args?.into_parts()?;
    let response = store(
        state
            .store
            .search(
                super::coordinator(),
                StoreSearchRequest {
                    query,
                    space_id,
                    kind,
                    limit: limit.unwrap_or(protocol::DEFAULT_SEARCH_LIMIT),
                },
            )
            .await,
    )?;
    text(&response)
}
