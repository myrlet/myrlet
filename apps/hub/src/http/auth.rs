//! Admin authentication wire surface: Web login/logout, and Admin credential management
//! routes (`hub-api.md#authentication-and-admin-credential-lifecycle`).

mod admin;
mod guard;
mod origin;
mod web;

pub use admin::{issue_credential, list_credentials, revoke_credential, rotate_web_token};
pub use guard::same_origin_guard;
pub use web::{web_login, web_logout};
