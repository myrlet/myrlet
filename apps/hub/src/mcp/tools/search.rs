//! Full-text search MCP tool over Hub Tasks, Space Chat messages, and Documents.

use protocol::SearchKind;
use serde::Deserialize;
use store::search::SearchRequest as StoreSearchRequest;

use super::{parse_space, store, text};
use crate::state::HubState;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct SearchArgs {
    query: String,
    space_id: Option<String>,
    kind: Option<SearchKind>,
    limit: Option<usize>,
}

pub(super) async fn search(
    state: &HubState,
    args: Result<SearchArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let space_id = args.space_id.as_deref().map(parse_space).transpose()?;
    if let Some(limit) = args.limit {
        if !(1..=protocol::MAX_SEARCH_LIMIT).contains(&limit) {
            return Err(format!(
                "limit must be between 1 and {}, got {limit}",
                protocol::MAX_SEARCH_LIMIT
            ));
        }
    }
    let response = store(
        state
            .store
            .search(
                super::coordinator(),
                StoreSearchRequest {
                    query: args.query,
                    space_id,
                    kind: args.kind,
                    limit: args.limit.unwrap_or(protocol::DEFAULT_SEARCH_LIMIT),
                },
            )
            .await,
    )?;
    text(&response)
}
