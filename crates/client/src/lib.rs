//! Shared authenticated HTTP and live SSE client for Myrlet Hub.
//!
//! One [`Client`] serves the CLI and other native callers over `reqwest`, using
//! canonical `protocol` wire DTOs only. There is no browser transport and
//! `wasm32-unknown-unknown` is not a supported target.

mod admin;
mod archive;
mod capabilities;
mod chat;
mod context;
mod control;
mod documents;
mod error;
mod inbox;
mod ops;
mod owner;
mod roles;
mod runtime_settings;
mod search;
mod spaces;
mod sse;
mod stream;
mod transport;
mod webhooks;
mod wire;
mod workers;

pub use admin::HubAdmin;
pub use error::{ClientError, HttpDetail, UnauthorizedDetail};
pub use ops::{normalize_http_url, validate_http_url, Client, HealthProbe};
pub use stream::EventStream;
pub use transport::{PublicProbe, CONNECT_TIMEOUT};
