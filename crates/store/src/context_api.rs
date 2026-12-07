//! Async `HubStore` facade for the scoped Prompts.

use myrlet_protocol::{DeletePromptResponse, Prompt, PromptListResponse, PutPromptRequest};

use crate::context;

store_facade! {
    conn,
    list_prompts() -> PromptListResponse { context::list_prompts(conn) }
    get_prompt(id: String) -> Prompt { context::get_prompt(conn, &id) }
    put_prompt(id: String, request: PutPromptRequest, now_ms: i64) -> Prompt {
        context::put_prompt(conn, &id, &request, now_ms)
    }
    delete_prompt(id: String) -> DeletePromptResponse { context::delete_prompt(conn, &id) }
}
