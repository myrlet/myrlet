//! Canonical Myrlet domain types, HTTP/WSS wire DTOs, and runtime path safety.

#[cfg(not(unix))]
compile_error!("Myrlet is Unix-only");

/// Generates the two associated token methods from one variant-to-literal list, so a closed
/// enum names each token exactly once.
macro_rules! wire_tokens {
    ($name:ident { $($variant:ident => $token:literal,)* }) => {
        impl $name {
            /// Canonical wire token.
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $token,)*
                }
            }

            /// Parse the canonical wire token; anything else is refused.
            pub fn parse(raw: &str) -> Option<Self> {
                match raw {
                    $($token => Some(Self::$variant),)*
                    _ => None,
                }
            }
        }
    };
}

mod activity;
mod admin;
mod api;
mod archive;
mod attention;
mod bundle;
mod capability;
mod chat;
mod context;
mod control;
mod credentials;
mod cursor;
mod deliverable;
mod document;
mod events;
mod id;
mod inbox;
mod inventory;
mod lifecycle;
mod local;
mod local_admin;
mod lock;
mod mcp;
mod mcp_args;
mod mcp_frames;
mod metrics;
mod owner_brief;
mod password;
mod paths;
mod progress;
mod result;
mod role;
mod round;
mod runtime_settings;
mod schedule;
mod snapshot;
mod space;
mod task;
mod time;
mod trust;
mod usage_stats;
mod webhook;
mod worker_api;
mod ws;

pub use activity::*;
pub use admin::*;
pub use api::*;
pub use archive::*;
pub use attention::*;
pub use bundle::*;
pub use capability::*;
pub use chat::*;
pub use context::*;
pub use control::*;
pub use credentials::*;
pub use deliverable::*;
pub use document::*;
pub use events::*;
pub use id::*;
pub use inbox::*;
pub use inventory::*;
pub use lifecycle::*;
pub use local::*;
pub use local_admin::*;
pub use lock::*;
pub use mcp::*;
pub use mcp_args::*;
pub use mcp_frames::*;
pub use metrics::*;
pub use owner_brief::*;
pub use password::*;
pub use paths::*;
pub use progress::*;
pub use result::*;
pub use role::*;
pub use round::*;
pub use runtime_settings::*;
pub use schedule::*;
pub use snapshot::*;
pub use space::*;
pub use task::*;
pub use time::*;
pub use trust::*;
pub use usage_stats::*;
pub use webhook::*;
pub use worker_api::*;
pub use ws::*;
