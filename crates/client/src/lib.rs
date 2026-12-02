//! Shared authenticated HTTP and resumable SSE client for Myrlet Hub.
//!
//! One [`Client`] serves the CLI and other native callers over `reqwest`, using
//! canonical `myrlet-protocol` wire DTOs only. There is no browser transport and
//! `wasm32-unknown-unknown` is not a supported target.

pub mod capabilities;
pub mod error;
pub mod ops;
pub mod sse;
pub mod stream;
pub mod transport;
mod wire;
pub mod workers;
pub mod workspaces;

pub use error::ClientError;
pub use ops::{decode_direct, Client};
pub use sse::{decode_hub_event, SseFrame, SseParser, MAX_FRAME_BYTES};
pub use stream::{EventStream, EVENT_CHANNEL_CAPACITY};
