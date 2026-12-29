//! Native Worker↔Hub communication library: verified TLS, the
//! WSS transport, Hub HTTP claim/reporting, the registration handshake, the session lease
//! heartbeat clock, the reconnect backoff policy, and origin-bound credential pairing.
//!
//! For third-party use, construct transports through [`setup::HubEndpoint`], which validates
//! the Hub URL, binds one Worker credential to that origin, and builds verified TLS/HTTP
//! policy with no redirects or environment proxy. It logs the non-loopback plaintext warning
//! through `tracing` and exposes [`setup::HubEndpoint::plaintext_warning`] for embedders
//! without a subscriber. The lower-level `HubReporter::new`,
//! `session::connect_and_register`, and `tls` builders are raw primitives whose callers must
//! enforce those same origin, credential, and transport preconditions themselves.
//!
//! This crate is the internal communication layer for the official Worker and CLI. It owns
//! no Task lifecycle, local Task store, Harness adapter, execution, cancellation, or process
//! recovery; those stay in the `execution` crate and the `worker` daemon. Its workspace dependencies are
//! `protocol` and the shared `http-transport` policy crate. Use `reporting::HubReporter::post_lifecycle` with the current connection token and the next
//! persisted `LifecycleReport`. A claim reserves a slot. Submit `Begin` only for observed
//! work. Submit `Settle` with any observed final output, Usage and Progress together.
//! Keep the exact request until its task and sequence are acknowledged, then advance.
//! Reconnection retries that same report and never the native prompt. An idle manual
//! execution retains its claim. Only a proven end authorizes `Finish`, including after
//! cancellation. A custom Worker may supply actual `Output` without native Turns.
//! See `docs/architecture/worker-protocol.md` for ordering and recovery.

pub mod credentials;
mod http;
pub mod reconnect;
pub mod reporting;
pub mod session;
pub mod setup;
pub mod tls;
pub mod wss;
