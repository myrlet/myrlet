//! Worker trust: approval, permission tier, attributes, and the Security & Trust policy.
//!
//! Split by decision surface so each module reads on its own: pairing and approval, the
//! policy matrix, the Admin-set attributes, and the claim lifecycle that must survive a
//! reconnect.

#[path = "common/mod.rs"]
mod common;

mod trust {
    mod approval;
    mod attributes;
    mod draining;
    mod helpers;
    mod lifecycle;
    mod permission_tier;
    mod policies;
    mod revocation;
}
