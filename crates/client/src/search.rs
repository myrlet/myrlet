//! Read-only full-text search over Tasks, Space Chat messages, and Coordinator Documents.

use protocol::{SearchKind, SearchResponse, SpaceId};

use crate::ops::{decode_direct, invalid_id, Client};
use crate::ClientError;

impl Client {
    /// Search indexed resources (`GET /v1/search`).
    pub async fn search(
        &self,
        query: &str,
        space_id: Option<&SpaceId>,
        kind: Option<SearchKind>,
        limit: Option<u8>,
    ) -> Result<SearchResponse, ClientError> {
        let mut params = url::form_urlencoded::Serializer::new(String::new());
        params.append_pair("q", query);
        if let Some(space_id) = space_id {
            if !space_id.is_canonical() {
                return Err(invalid_id());
            }
            params.append_pair("spaceId", space_id.as_str());
        }
        if let Some(kind) = kind {
            params.append_pair("kind", kind.as_str());
        }
        if let Some(limit) = limit {
            params.append_pair("limit", &limit.to_string());
        }
        let path = format!("/v1/search?{}", params.finish());
        decode_direct(&self.get(&path).await?)
    }
}
