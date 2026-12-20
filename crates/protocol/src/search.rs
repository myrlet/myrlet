//! Full-text search DTOs over Tasks, Space Chat messages, and Coordinator Documents.
//!
//! Search is read-only. Results carry a highlighted snippet, the result kind and resource
//! ID, its Space when one applies, and the resource's last-updated or created timestamp.
//! Existing Space read visibility and Coordinator Document tier rules still apply.

use serde::{Deserialize, Serialize};

use crate::id::SpaceId;

/// Default number of results returned by one search.
pub const DEFAULT_SEARCH_LIMIT: usize = 20;
/// Maximum number of results returned by one search.
pub const MAX_SEARCH_LIMIT: usize = 100;
/// Maximum UTF-8 byte length of one search query.
pub const MAX_SEARCH_QUERY_BYTES: usize = 256;

/// Resource family searched by one query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchKind {
    Task,
    Message,
    Doc,
}

wire_tokens! {
    SearchKind {
        Task => "task",
        Message => "message",
        Doc => "doc",
    }
}

/// One matching resource with its highlighted snippet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub kind: SearchKind,
    /// Task ID, `msg_...` message ID, or Document slot ID.
    pub id: String,
    /// The owning Space, or `null` for `hub:memory`.
    pub space_id: Option<SpaceId>,
    /// FTS5 snippet with matched terms wrapped in `<mark>` and `</mark>`. The surrounding
    /// text is raw source Markdown (or HTML present in the source); renderers must treat the
    /// whole snippet as untrusted text and escape it rather than injecting it as HTML.
    pub snippet: String,
    /// Task `updatedAtMs`, message `createdAtMs`, or Document `updatedAtMs`.
    pub timestamp_ms: i64,
}

/// `GET /v1/search` response: relevance-ordered results, at most `limit`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResponse {
    pub results: Vec<SearchResult>,
}
