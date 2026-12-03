//! Hub-managed prompt and skill catalog, scope bindings, and claim snapshots.

mod bindings;
mod catalog;
mod snapshot;

pub(crate) use bindings::remove_workspace_binding;
pub use bindings::{get_bindings, set_bindings};
pub use catalog::{get_prompt, get_skill, list_prompts, list_skills, put_prompt, put_skill};
pub use snapshot::{load_claimed_context, resolve_context_snapshot};
