//! Prompt management and the scoped claim snapshot (`context.md`).
//!
//! There is at most one Prompt per scope: `hub`, `space:<spaceId>`, or
//! `worker:<workerId>`. An absent row means the scope has no Prompt; the old named
//! catalog and its Scope lists no longer exist.

mod prompt;
mod snapshot;

pub(crate) use prompt::remove_space_prompt;
pub use prompt::{delete_prompt, get_prompt, list_prompts, put_prompt};
pub use snapshot::{load_claimed_context, resolve_context_snapshot};
