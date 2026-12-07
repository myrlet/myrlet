//! Admin authentication wire surface: Device Authorization, Web login/logout, and Admin
//! credential management routes (`hub-api.md#authentication-and-admin-credential-lifecycle`).

mod admin;
mod device;
mod guard;
mod origin;
mod web;

pub use admin::{
    approve_device_request, deny_device_request, list_credentials, list_device_requests,
    revoke_credential, rotate_web_token,
};
pub use device::{create_device_request, device_token};
pub use guard::same_origin_guard;
pub use web::{web_login, web_logout};
