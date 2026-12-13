//! Native Worker↔Hub communication library: mandatory verified TLS, the `myrlet.worker/1`
//! WSS transport, Hub HTTP claim/reporting, the registration handshake, the session lease
//! heartbeat clock, the reconnect backoff policy, and origin-bound credential pairing.
//!
//! This crate is the internal communication layer for the official Worker and CLI. It owns
//! no Task lifecycle, local Task store, Harness adapter, execution, cancellation, or process
//! recovery; those stay in the `execution` crate and the `worker` daemon. It depends only on
//! `protocol` and adds no wire kind or runtime capability.

pub mod credentials;
pub mod reconnect;
pub mod reporting;
pub mod session;
pub mod tls;
pub mod wss;
