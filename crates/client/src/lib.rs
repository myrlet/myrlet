//! Shared authenticated HTTP and resumable SSE client for Myrlet Hub.
//!
//! One [`Client`] serves the CLI and other native callers over `reqwest`, using
//! canonical `myrlet-protocol` wire DTOs only. There is no browser transport and
//! `wasm32-unknown-unknown` is not a supported target.

mod admin;
mod capabilities;
mod context;
mod control;
mod error;
mod ops;
mod spaces;
mod sse;
mod stream;
mod transport;
mod wire;
mod workers;

pub use admin::{
    poll_device_token, probe_hub_identity, start_device_authorization, transport_for, HubAdmin,
};
pub use error::{ClientError, HttpDetail, UnauthorizedDetail};
pub use ops::{decode_direct, Client};
pub use sse::{decode_hub_event, SseFrame, SseParser, MAX_FRAME_BYTES};
pub use stream::{EventStream, EVENT_CHANNEL_CAPACITY};
