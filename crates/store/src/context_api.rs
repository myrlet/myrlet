//! Async `HubStore` facade for the prompt/skill catalog and scope bindings.

use myrlet_protocol::{
    Binding, Prompt, PromptListResponse, PutPromptRequest, PutSkillRequest, SetBindingsRequest,
    Skill, SkillListResponse,
};

use crate::{context, HubStore, StoreError};

impl HubStore {
    pub async fn list_prompts(&self) -> Result<PromptListResponse, StoreError> {
        self.db.call(|conn| context::list_prompts(conn)).await
    }

    pub async fn get_prompt(&self, name: String) -> Result<Prompt, StoreError> {
        self.db
            .call(move |conn| context::get_prompt(conn, &name))
            .await
    }

    pub async fn put_prompt(
        &self,
        name: String,
        request: PutPromptRequest,
        now_ms: i64,
    ) -> Result<Prompt, StoreError> {
        self.db
            .call(move |conn| context::put_prompt(conn, &name, &request, now_ms))
            .await
    }

    pub async fn list_skills(&self) -> Result<SkillListResponse, StoreError> {
        self.db.call(|conn| context::list_skills(conn)).await
    }

    pub async fn get_skill(&self, name: String) -> Result<Skill, StoreError> {
        self.db
            .call(move |conn| context::get_skill(conn, &name))
            .await
    }

    pub async fn put_skill(
        &self,
        name: String,
        request: PutSkillRequest,
        now_ms: i64,
    ) -> Result<Skill, StoreError> {
        self.db
            .call(move |conn| context::put_skill(conn, &name, &request, now_ms))
            .await
    }

    pub async fn set_bindings(
        &self,
        scope: String,
        request: SetBindingsRequest,
        now_ms: i64,
    ) -> Result<Binding, StoreError> {
        self.db
            .call(move |conn| context::set_bindings(conn, &scope, &request, now_ms))
            .await
    }

    pub async fn get_bindings(&self, scope: String) -> Result<Binding, StoreError> {
        self.db
            .call(move |conn| context::get_bindings(conn, &scope))
            .await
    }
}
