//! Canonical Myrlet V1 domain types, HTTP/WSS wire DTOs, and runtime path safety.

#[cfg(not(unix))]
compile_error!("Myrlet V1 is Unix-only");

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
mod bundle;
mod capability;
mod context;
mod control;
mod credentials;
mod deliverable;
mod id;
mod inbox;
mod inventory;
mod lifecycle;
mod local;
mod local_admin;
mod lock;
mod metrics;
mod password;
mod paths;
mod progress;
mod result;
mod round;
mod snapshot;
mod space;
mod task;
mod time;
mod trust;
mod worker_api;
mod ws;

/// Protocol version identifier for the Myrlet Worker WSS channel.
pub const WORKER_PROTOCOL_VERSION: &str = "myrlet.worker/2";

/// Schema version identifier for `GET /v1/snapshot`.
pub const SNAPSHOT_SCHEMA_VERSION: &str = "myrlet.snapshot/v1";

pub use activity::*;
pub use admin::*;
pub use api::*;
pub use archive::*;
pub use bundle::*;
pub use capability::*;
pub use context::*;
pub use control::*;
pub use credentials::*;
pub use deliverable::*;
pub use id::*;
pub use inbox::*;
pub use inventory::*;
pub use lifecycle::*;
pub use local::*;
pub use local_admin::*;
pub use lock::*;
pub use metrics::*;
pub use password::*;
pub use paths::*;
pub use progress::*;
pub use result::*;
pub use round::*;
pub use snapshot::*;
pub use space::*;
pub use task::*;
pub use time::*;
pub use trust::*;
pub use worker_api::*;
pub use ws::*;
