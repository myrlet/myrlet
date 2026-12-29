//! Hub HTTP DTOs for Task management and fleet reads (`camelCase` on the wire).
//!
//! Task mutations are serialized by the single SQLite writer, which checks preconditions
//! inside each transaction, plus the unique claim.

use serde::{Deserialize, Serialize};

mod enrollment;
mod stats;
mod task;
mod update;

#[cfg(test)]
mod tests;

pub use enrollment::*;
pub use stats::*;
pub use task::*;
pub use update::*;

/// Maximum accepted JSON request body for Hub HTTP writes.
///
/// The Worker derives its Activity upload budget from this same bound so the two crates
/// cannot drift into accepting and producing different maximum request sizes.
pub const MAX_REQUEST_BODY_BYTES: usize = 2 * 1024 * 1024;

/// Stable error body; never leaks internal SQLite causes.
///
/// A permission-tier denial carries the required tier and the caller's current tier so a
/// client can explain the failure without inventing its own policy. Both are absent on
/// every other error, including `401`, which must not describe the credential, and the
/// ownership denial `403 NotTaskOwner`.
///
/// `field`, `param`, and `hint` let a caller that never reads the documentation correct a
/// rejected request without guessing: they name the offending body field, query/path/header
/// parameter, and the next action. `revision` is present only on a Document optimistic-lock
/// `409 Conflict`. `requestId` is present only on `5xx`, where it correlates the response
/// with the Hub log; it is never an authorization or lookup capability.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorResponse {
    pub error: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub param: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_tier: Option<String>,
    /// The current Document revision on a `409 Conflict` optimistic-lock failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
}

/// `GET /v1/health` body: process liveness plus optional Hub build identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthResponse {
    pub status: String,
    /// Hub package version, omitted only by older or third-party responders.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Embedded Git revision when the Hub was built from a checkout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}
