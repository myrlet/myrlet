//! Scoped Prompt management over the native client (`GET|PUT|DELETE /v1/prompts`.
//!
//! A Prompt ID is `hub`, `space:<spaceId>`, or `worker:<workerId>`; the client validates it
//! with the protocol rule before it is interpolated into a path segment.

use protocol::{DeletePromptResponse, Prompt, PromptListResponse, PromptScope, PutPromptRequest};

use crate::error::ClientError;
use crate::ops::{decode_direct, Client};
use crate::wire::encode_json;

/// Reject a malformed Prompt ID before it can reach a URL.
fn prompt_segment(id: &str) -> Result<String, ClientError> {
    PromptScope::parse(id)
        .map(|scope| scope.id())
        .ok_or_else(|| {
            ClientError::InvalidArgument(
                "a Prompt ID must be hub, space:<space-id>, or worker:<worker-id>".to_string(),
            )
        })
}

impl Client {
    /// Configured Prompts, id-ordered (`GET /v1/prompts`).
    pub async fn list_prompts(&self) -> Result<PromptListResponse, ClientError> {
        decode_direct(&self.get("/v1/prompts").await?)
    }

    /// One configured Prompt (`GET /v1/prompts/{id}`).
    pub async fn get_prompt(&self, id: &str) -> Result<Prompt, ClientError> {
        let id = prompt_segment(id)?;
        decode_direct(&self.get(&format!("/v1/prompts/{id}")).await?)
    }

    /// Create or replace one scope's Prompt (`PUT /v1/prompts/{id}`).
    pub async fn put_prompt(
        &self,
        id: &str,
        request: &PutPromptRequest,
    ) -> Result<Prompt, ClientError> {
        let id = prompt_segment(id)?;
        let path = format!("/v1/prompts/{id}");
        decode_direct(
            &self
                .exchange(
                    reqwest::Method::PUT,
                    &path,
                    true,
                    None,
                    Some(encode_json(request)),
                )
                .await?,
        )
    }

    /// Delete one scope's Prompt (`DELETE /v1/prompts/{id}`).
    pub async fn delete_prompt(&self, id: &str) -> Result<DeletePromptResponse, ClientError> {
        let id = prompt_segment(id)?;
        let path = format!("/v1/prompts/{id}");
        decode_direct(
            &self
                .exchange(reqwest::Method::DELETE, &path, true, None, None)
                .await?,
        )
    }
}
