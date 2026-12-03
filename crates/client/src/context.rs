//! Prompt/skill catalog and scope binding operations over the native client.

use myrlet_protocol::{
    Binding, Prompt, PromptListResponse, PutPromptRequest, PutSkillRequest, SetBindingsRequest,
    Skill, SkillListResponse,
};

use crate::error::ClientError;
use crate::ops::{decode_direct, invalid_segment, Client};
use crate::wire::encode_json;

impl Client {
    pub async fn list_prompts(&self) -> Result<PromptListResponse, ClientError> {
        decode_direct(&self.get("/v1/prompts").await?)
    }

    pub async fn get_prompt(&self, name: &str) -> Result<Prompt, ClientError> {
        if name.is_empty() || name.contains('/') {
            return Err(invalid_segment());
        }
        decode_direct(&self.get(&format!("/v1/prompts/{name}")).await?)
    }

    pub async fn put_prompt(
        &self,
        name: &str,
        request: &PutPromptRequest,
    ) -> Result<Prompt, ClientError> {
        if name.is_empty() || name.contains('/') {
            return Err(invalid_segment());
        }
        let path = format!("/v1/prompts/{name}");
        decode_direct(
            &self
                .exchange("PUT", &path, true, None, Some(encode_json(request)))
                .await?,
        )
    }

    pub async fn list_skills(&self) -> Result<SkillListResponse, ClientError> {
        decode_direct(&self.get("/v1/skills").await?)
    }

    pub async fn get_skill(&self, name: &str) -> Result<Skill, ClientError> {
        if name.is_empty() || name.contains('/') {
            return Err(invalid_segment());
        }
        decode_direct(&self.get(&format!("/v1/skills/{name}")).await?)
    }

    pub async fn put_skill(
        &self,
        name: &str,
        request: &PutSkillRequest,
    ) -> Result<Skill, ClientError> {
        if name.is_empty() || name.contains('/') {
            return Err(invalid_segment());
        }
        let path = format!("/v1/skills/{name}");
        decode_direct(
            &self
                .exchange("PUT", &path, true, None, Some(encode_json(request)))
                .await?,
        )
    }

    pub async fn get_bindings(&self, scope: &str) -> Result<Binding, ClientError> {
        if scope.is_empty() || scope.contains('/') {
            return Err(invalid_segment());
        }
        decode_direct(&self.get(&format!("/v1/bindings/{scope}")).await?)
    }

    pub async fn set_bindings(
        &self,
        scope: &str,
        request: &SetBindingsRequest,
    ) -> Result<Binding, ClientError> {
        if scope.is_empty() || scope.contains('/') {
            return Err(invalid_segment());
        }
        let path = format!("/v1/bindings/{scope}");
        decode_direct(
            &self
                .exchange("PUT", &path, true, None, Some(encode_json(request)))
                .await?,
        )
    }
}
