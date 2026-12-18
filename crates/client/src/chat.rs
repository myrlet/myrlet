//! Space Chat timeline operations over the unified `messages` table.

use protocol::{CreateSpaceMessageRequest, SpaceId, SpaceMessage, SpaceMessagePage};

use crate::ops::{decode_direct, invalid_id, Client};
use crate::wire::encode_json;
use crate::ClientError;

impl Client {
    /// Bounded newest-first Space Chat timeline (`GET /v1/spaces/{id}/messages`).
    pub async fn list_space_messages(
        &self,
        space_id: &SpaceId,
        limit: Option<u8>,
        before: Option<&str>,
    ) -> Result<SpaceMessagePage, ClientError> {
        if !space_id.is_canonical() {
            return Err(invalid_id());
        }
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        if let Some(limit) = limit {
            query.append_pair("limit", &limit.to_string());
        }
        if let Some(before) = before {
            query.append_pair("before", before);
        }
        let query = query.finish();
        let mut path = format!("/v1/spaces/{space_id}/messages");
        if !query.is_empty() {
            path.push('?');
            path.push_str(&query);
        }
        decode_direct(&self.get(&path).await?)
    }

    /// Post one Space Chat message (`POST /v1/spaces/{id}/messages`).
    pub async fn create_space_message(
        &self,
        key: &str,
        space_id: &SpaceId,
        request: &CreateSpaceMessageRequest,
    ) -> Result<SpaceMessage, ClientError> {
        if !space_id.is_canonical() {
            return Err(invalid_id());
        }
        let path = format!("/v1/spaces/{space_id}/messages");
        decode_direct(&self.post(&path, Some(key), encode_json(request)).await?)
    }
}
