//! The stub Hub. `server` owns the recorded writes and the launch path, `scenarios` exposes
//! the `start_with_*` constructors tests call, and the remaining files are one protocol area
//! each (claim, task writes, archives, deliverables, frames, connection checks, WSS).

mod archive;
mod auth;
mod claim;
mod deliverable;
mod frames;
mod handlers;
mod scenarios;
mod server;
mod ws;

pub use claim::ClaimFixture;
pub use frames::*;
pub use scenarios::*;
pub use server::{
    ActivityCommit, ArtifactUpload, DelayedArtifactReply, DeliverableMode, LifecycleAttempt,
    Report, StubHub,
};
