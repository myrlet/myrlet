//! Stub-Hub scenario constructors. Each one starts the shared server with the options that
//! model one Hub behaviour, so a topic module reads as the scenario it exercises.

use std::sync::Arc;

use axum::http::StatusCode;
use flate2::write::GzEncoder;
use flate2::Compression;

use protocol::{sha256_hex, ExecutorKind};

use super::archive::ConfirmedArchive;
use super::claim::ClaimFixture;
use super::server::{launch, DelayedArtifactReply, DeliverableMode, Options, StubHub};

/// Start the stub Hub in its default mode.
pub async fn start() -> StubHub {
    launch(Options::default()).await
}

/// A stub Hub that accepts, retries, or permanently rejects Deliverable writes.
pub async fn start_with_deliverable_mode(mode: DeliverableMode) -> StubHub {
    launch(Options {
        deliverable_mode: mode,
        ..Options::default()
    })
    .await
}

/// Commit the first Artifact PUT, then hold its successful response until `gate` is notified.
pub async fn start_with_artifact_gate(gate: Arc<tokio::sync::Notify>) -> StubHub {
    launch(Options {
        artifact_gate: Some(gate),
        ..Options::default()
    })
    .await
}

/// Hold every Artifact PUT until the test calls `release_artifact_uploads`.
pub async fn start_with_artifact_hold() -> StubHub {
    launch(Options {
        artifact_hold: true,
        ..Options::default()
    })
    .await
}

/// Hold every Worker-scoped Task read until the test calls `release_task_reads`.
pub async fn start_with_task_read_hold() -> StubHub {
    launch(Options {
        task_read_hold: true,
        ..Options::default()
    })
    .await
}

/// Hold the first Artifact PUT until `gate` is notified, then answer it with one of the
/// three 409 classifications. Later Artifact PUTs succeed normally.
pub async fn start_with_delayed_artifact_reply(
    gate: Arc<tokio::sync::Notify>,
    reply: DelayedArtifactReply,
) -> StubHub {
    launch(Options {
        delayed_artifact_reply: Some((gate, reply)),
        ..Options::default()
    })
    .await
}

/// A stub Hub whose first welcome advertises a stale connection token, so the first Progress
/// write is rejected and the Worker must reconnect and retry with the new one.
pub async fn start_with_stale_first_connection() -> StubHub {
    launch(Options {
        stale_first_connection: true,
        ..Options::default()
    })
    .await
}

/// Hold Result A until the test releases a gateway timeout while WSS stays connected.
pub async fn start_with_result_timeout(gate: Arc<tokio::sync::Notify>) -> StubHub {
    launch(Options {
        result_gate: Some((gate, StatusCode::GATEWAY_TIMEOUT)),
        ..Options::default()
    })
    .await
}

/// Gate a Result write with `gate` and release it with an OK response.
pub async fn start_with_result_gate(gate: Arc<tokio::sync::Notify>) -> StubHub {
    launch(Options {
        result_gate: Some((gate, StatusCode::OK)),
        ..Options::default()
    })
    .await
}

/// Start a stub Hub whose first claim commits and then truncates its acknowledgement.
pub async fn start_with_lost_claim_reply() -> StubHub {
    launch(Options {
        lose_first_claim_reply: true,
        ..Options::default()
    })
    .await
}

/// Start a stub Hub whose first claim commits the requested Task but replies with a different
/// Task ID, so the Worker must treat the admission as ambiguous and replay the claim.
pub async fn start_with_mismatched_first_claim() -> StubHub {
    launch(Options {
        mismatch_first_claim: true,
        ..Options::default()
    })
    .await
}

/// Start a stub Hub that refuses the first claim because its complete Context is too large,
/// then commits later claims as usual (the operator shortened a Prompt in between).
pub async fn start_with_oversized_first_claim() -> StubHub {
    launch(Options {
        oversize_first_claim: true,
        ..Options::default()
    })
    .await
}

/// Start a stub Hub that refuses the given Slots with `409 SlotOccupied`.
pub async fn start_with_occupied_slots(slots: &[&str]) -> StubHub {
    launch(Options {
        occupied_slots: slots.iter().map(|slot| (*slot).to_owned()).collect(),
        ..Options::default()
    })
    .await
}

/// Start a stub Hub whose claims are always refused as already held by another Worker.
pub async fn start_with_refused_claim() -> StubHub {
    launch(Options {
        claim_refused: true,
        ..Options::default()
    })
    .await
}

/// Start a stub Hub that answers a Result write with an undecodable success body.
pub async fn start_with_malformed_result_reply() -> StubHub {
    launch(Options {
        malformed_result_reply: true,
        ..Options::default()
    })
    .await
}

/// Start a stub Hub that accepts claims and cancellations but fails every lifecycle Finish.
pub async fn start_with_failing_finish() -> StubHub {
    launch(Options {
        finish_fails: true,
        ..Options::default()
    })
    .await
}

/// Start a stub Hub that records lifecycle posts and then refuses every one.
pub async fn start_with_failing_lifecycle() -> StubHub {
    launch(Options {
        lifecycle_fails: true,
        ..Options::default()
    })
    .await
}

/// Accept the first lifecycle report, lose its acknowledgement, and answer an exact retry
/// with `duplicate: true`.
pub async fn start_with_lost_first_lifecycle_reply() -> StubHub {
    launch(Options {
        lose_first_lifecycle_reply: true,
        ..Options::default()
    })
    .await
}

/// Hold one claim response until the test releases it.
pub async fn start_with_held_claim() -> StubHub {
    let gate = Arc::new(tokio::sync::Notify::new());
    launch(Options {
        claim_gate: Some(gate),
        ..Options::default()
    })
    .await
}

/// Hold one claim response until the test releases it, resolving the committed Task as
/// `codex`.
pub async fn start_with_held_codex_claim() -> StubHub {
    let gate = Arc::new(tokio::sync::Notify::new());
    launch(Options {
        claim_gate: Some(gate),
        executor_kind: Some(ExecutorKind::Codex),
        ..Options::default()
    })
    .await
}

/// A stub Hub that resolves claims as `manual` interactive executions.
pub async fn start_with_manual_executor(kind: ExecutorKind) -> StubHub {
    start_with_claim_fixture(
        kind,
        ClaimFixture {
            completion_policy: Some(protocol::CompletionPolicy::Manual),
            ..ClaimFixture::default()
        },
    )
    .await
}

/// A stub Hub that resolves claims as `manual` executions under a whole-execution timeout.
pub async fn start_with_manual_timeout(kind: ExecutorKind, seconds: u64) -> StubHub {
    start_with_claim_fixture(
        kind,
        ClaimFixture {
            completion_policy: Some(protocol::CompletionPolicy::Manual),
            timeout_seconds: Some(seconds),
            ..ClaimFixture::default()
        },
    )
    .await
}

pub async fn start_with_claim_fixture(kind: ExecutorKind, fixture: ClaimFixture) -> StubHub {
    launch(Options {
        executor_kind: Some(kind),
        claim_fixture: Some(fixture),
        ..Options::default()
    })
    .await
}

/// Resolve claims as the `claude` Executor kind.
pub async fn start_with_claude_executor() -> StubHub {
    launch(Options {
        executor_kind: Some(ExecutorKind::Claude),
        ..Options::default()
    })
    .await
}

/// Start a stub Hub whose first `count` Progress writes answer with a server error while
/// still observing the request, as if the acknowledgement were lost after storage.
pub async fn start_with_lost_progress_ack(count: usize) -> StubHub {
    launch(Options {
        progress_failures: count,
        ..Options::default()
    })
    .await
}

/// Resolve claims as the `claude` Executor kind and fail the first `count` Progress writes.
pub async fn start_with_claude_lost_progress_ack(count: usize) -> StubHub {
    launch(Options {
        executor_kind: Some(ExecutorKind::Claude),
        progress_failures: count,
        ..Options::default()
    })
    .await
}

/// Observe the Progress report, then hold its successful response until released.
pub async fn start_with_progress_gate(gate: Arc<tokio::sync::Notify>) -> StubHub {
    launch(Options {
        progress_gate: Some(gate),
        ..Options::default()
    })
    .await
}

/// Like [`start_with_progress_gate`], but only the first Progress response is held. The
/// explicit `progress sync` under test is that first request; a later fallback poll then
/// answers normally instead of stealing the gate meant for the manual sync.
pub async fn start_with_progress_gate_once(gate: Arc<tokio::sync::Notify>) -> StubHub {
    launch(Options {
        progress_gate: Some(gate),
        progress_gate_once: true,
        ack_heartbeats: true,
        ..Options::default()
    })
    .await
}

/// Fail the `attempt`-th (1-based) Activity request with `status`. A `413` is rejected before
/// storage; every other status is observed/accepted first, modelling a lost acknowledgement.
pub async fn start_with_activity_failure(attempt: usize, status: StatusCode) -> StubHub {
    launch(Options {
        activity_fail_at: Some((attempt, status)),
        ..Options::default()
    })
    .await
}

/// Commit the first accepted Activity batch, then hold its successful response until `gate`
/// is notified.
pub async fn start_with_activity_gate(gate: Arc<tokio::sync::Notify>) -> StubHub {
    launch(Options {
        activity_gate: Some(gate),
        ..Options::default()
    })
    .await
}

/// Start a stub Hub that already holds `text` as its Result, so an identical replay is a
/// duplicate rather than a new value.
pub async fn start_with_result_state(text: &str) -> StubHub {
    launch(Options {
        initial_result: Some(text.to_owned()),
        ..Options::default()
    })
    .await
}

/// Start a stub Hub whose archive chunk and finalize requests fail, modelling an interrupted
/// upload that must converge on a later attempt (including after a Worker restart).
pub async fn start_with_archive_failure() -> StubHub {
    launch(Options {
        archive_fails: true,
        ack_heartbeats: true,
        ..Options::default()
    })
    .await
}

/// Hold the first archive PUT for one Task until the test releases it.
pub async fn start_with_archive_gate(task_id: &str) -> StubHub {
    launch(Options {
        archive_gate: Some((task_id.to_owned(), Arc::new(tokio::sync::Notify::new()))),
        ..Options::default()
    })
    .await
}

/// Start a stub Hub that already holds a confirmed archive for a different stdout stream.
/// Chunk receipts report the immutable archive as confirmed, and finalization conflicts unless
/// the Worker's declared uncompressed facts match the confirmed stream.
pub async fn start_with_confirmed_archive(raw: &[u8]) -> StubHub {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    std::io::Write::write_all(&mut encoder, raw).expect("gzip fixture");
    let compressed = encoder.finish().expect("gzip fixture");
    launch(Options {
        initial_archive: Some(ConfirmedArchive {
            compressed,
            raw_length: raw.len() as u64,
            raw_sha256: sha256_hex(raw),
        }),
        ..Options::default()
    })
    .await
}
