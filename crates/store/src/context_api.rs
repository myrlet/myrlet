//! Async `HubStore` facade for the scoped Prompts.

use myrlet_protocol::{
    DeletePromptResponse, Prompt, PromptListResponse, PutPromptRequest, TaskDefinition, WorkerId,
};

use crate::context;

store_facade! {
    conn,
    list_prompts() -> PromptListResponse { context::list_prompts(conn) }
    get_prompt(id: String) -> Prompt { context::get_prompt(conn, &id) }
    put_prompt(id: String, request: PutPromptRequest, now_ms: i64) -> Prompt {
        context::put_prompt(conn, &id, &request, now_ms)
    }
    delete_prompt(id: String) -> DeletePromptResponse { context::delete_prompt(conn, &id) }
    /// Measure the Context a first claim by `worker_id` would capture now, without claiming:
    /// `ContextSnapshotTooLarge` while it still exceeds the budget.
    check_claim_context(worker_id: WorkerId, definition: TaskDefinition) -> () {
        context::resolve_context_snapshot(conn, &definition.space_id, &worker_id, &definition)
            .map(|_| ())
    }
}
