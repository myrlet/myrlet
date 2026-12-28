//! Typed-locator verbs: `show`, `create`, `update`, `delete`, `approve`, `deny`, `rotate`,
//! and `revoke`.
//!
//! clap parses each verb's flags; this module selects the operation from the locator kind
//! and refuses a flag that does not apply to that kind.

mod auth;
mod create;
mod helpers;
mod show;
mod update;

pub(super) use auth::{approve, revoke, rotate};
pub(super) use create::CreateArgs;
pub(super) use helpers::require_local;
pub(super) use show::{delete, show};
pub(super) use update::UpdateArgs;
