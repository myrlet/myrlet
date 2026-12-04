//! Async `HubStore` facade for the prompt/skill catalog and scope bindings.

use myrlet_protocol::{
    Binding, Prompt, PromptListResponse, PutPromptRequest, PutSkillRequest, SetBindingsRequest,
    Skill, SkillListResponse,
};

use crate::context;

store_facade! {
    conn,
    list_prompts() -> PromptListResponse { context::list_prompts(conn) }
    get_prompt(name: String) -> Prompt { context::get_prompt(conn, &name) }
    put_prompt(name: String, request: PutPromptRequest, now_ms: i64) -> Prompt {
        context::put_prompt(conn, &name, &request, now_ms)
    }
    list_skills() -> SkillListResponse { context::list_skills(conn) }
    get_skill(name: String) -> Skill { context::get_skill(conn, &name) }
    put_skill(name: String, request: PutSkillRequest, now_ms: i64) -> Skill {
        context::put_skill(conn, &name, &request, now_ms)
    }
    set_bindings(scope: String, request: SetBindingsRequest, now_ms: i64) -> Binding {
        context::set_bindings(conn, &scope, &request, now_ms)
    }
    get_bindings(scope: String) -> Binding { context::get_bindings(conn, &scope) }
}
