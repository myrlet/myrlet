//! Scoped Prompts, the claim snapshot, and the complete local Task Context.
//!
//! Hub, each Space, and each Worker own at most one optional Markdown Prompt. The first
//! committed claim captures the three texts; the Worker combines them with the claimed
//! Task into one [`TaskContext`] returned by `myrlet context <task-id>`
//! (`docs/architecture/context.md`).

mod facts;
mod prompt;
mod render;
mod snapshot;

pub use facts::TaskRuntimeFacts;
pub use prompt::{
    is_default_prompt, is_named_prompt_key, validate_prompt_text, DeletePromptResponse, Prompt,
    PromptListResponse, PromptScope, PromptSummary, PromptValidationError, PutPromptRequest,
    DEFAULT_HUB_PROMPT, HUB_PROMPT_NAME, MAX_PROMPT_KEY_CHARS, MAX_PROMPT_TEXT_BYTES,
    PROMPT_ID_RULE,
};
pub use snapshot::{
    ClaimContextSnapshot, ContextSection, ContextTask, TaskContext, MAX_CONTEXT_BYTES,
};
