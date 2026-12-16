//! Shared authenticated HTTP and live SSE client for Myrlet Hub.
//!
//! One [`Client`] serves the CLI and other native callers over `reqwest`, using
//! canonical `protocol` wire DTOs only. There is no browser transport and
//! `wasm32-unknown-unknown` is not a supported target.

mod admin;
mod capabilities;
mod context;
mod control;
mod error;
mod inbox;
mod ops;
mod spaces;
mod sse;
mod stream;
mod task_inputs;
mod transport;
mod wire;
mod workers;

pub use admin::{poll_device_token, start_device_authorization, HubAdmin};
pub use error::{ClientError, HttpDetail, UnauthorizedDetail};
pub use ops::Client;
pub use stream::EventStream;
