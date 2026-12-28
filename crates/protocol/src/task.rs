//! Durable Task domain types: the ten-state lifecycle, immutable definition, and Hub record.
//!
//! A Task carries its own claim (Worker, Slot, Executor kind, cancel state), its derived
//! Round aggregates, its Result deliverable, and its run record (`task-model.md`). Rounds
//! themselves are owned by [`crate::round`]; the Task never stores a Task-level Progress,
//! Usage, or Round count.

mod definition;
mod dependency;
mod identity;
mod lifecycle;
mod record;
mod routing;
mod validation;

pub use definition::*;
pub use dependency::*;
pub use identity::*;
pub use lifecycle::*;
pub use record::*;
pub use routing::*;
pub use validation::*;

/// How long a terminal Task stays unarchived before the Hub marks it Archived.
pub const TASK_ARCHIVE_AFTER_TERMINAL_MS: i64 = 24 * 60 * 60 * 1_000;
/// How long a Worker keeps its Task runtime directory after the Hub's archive stamp.
pub const TASK_LOCAL_CLEANUP_AFTER_ARCHIVE_MS: i64 = 72 * 60 * 60 * 1_000;

pub const MAX_TITLE_CHARS: usize = 256;
pub const MAX_PROMPT_BYTES: usize = 64 * 1024;
pub const MAX_TAGS: usize = 64;
pub const MAX_TAG_CHARS: usize = 64;
pub const MAX_DEPENDENCIES: usize = 64;
pub const MAX_EXTERNAL_REFERENCES: usize = 32;
/// Upper bound on the optional immutable `clientRef` correlation string, in bytes.
pub const MAX_CLIENT_REF_BYTES: usize = 128;
/// Upper bound on the soft `execution.preferredModel` string, in bytes; matches the
/// reported model-name bound.
pub const MAX_PREFERRED_MODEL_BYTES: usize = 128;

#[cfg(test)]
mod tests;
