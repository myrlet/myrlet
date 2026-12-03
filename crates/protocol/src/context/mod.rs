//! Hub-managed prompt and skill catalogs, scope bindings, and the claim snapshot.
//!
//! Prompts and skills are separate namespaces. A binding names catalog entries in order;
//! the first claim resolves the Hub, Workspace, and claiming Worker scopes into one
//! immutable snapshot (`docs/architecture/context.md`).

mod bindings;
mod catalog;
mod local;
mod snapshot;
mod validation;

pub use bindings::{
    is_workspace_scope_id, parse_binding_scope, unique_binding_names, Binding, BindingScope,
    SetBindingsRequest,
};
pub use catalog::{
    Prompt, PromptListResponse, PromptSummary, PutPromptRequest, PutSkillRequest, Skill, SkillFile,
    SkillFileSummary, SkillListResponse, SkillSummary,
};
pub use local::{
    page_text, ContextIndex, ContextIndexPrompt, ContextIndexSkill, ContextPage,
    MAX_CONTEXT_INDEX_ENTRIES, MAX_CONTEXT_PAGE_BYTES,
};
pub use snapshot::{ClaimContextSnapshot, ContextPrompt, ContextSkill, ContextSkillFile};
pub use validation::{
    derive_skill_description, is_context_name, validate_prompt, validate_skill,
    ContextValidationError, MAX_CONTEXT_NAME_CHARS, MAX_CONTEXT_SNAPSHOT_BYTES,
};
