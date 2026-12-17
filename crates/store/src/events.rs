//! Best-effort invalidations. Handlers publish only after the transaction commits.
//!
//! Presence is the one kind this list carries without a store emitter: the Hub's connection
//! state owns that transition, while the list stays the one canonical wire-kind set.
use protocol::HubEventEnvelope;
use serde_json::Value;

/// Every event kind the store can emit, each named through its owning constant.
///
/// The shared Web fixture and `crates/store/tests/event_kinds_test.rs` compare their
/// coverage against this list. Add a new emitted kind here and in the fixture in the same
/// change; the constants (not a second string literal) remain the canonical definition.
pub const EMITTED_EVENT_KINDS: &[&str] = &[
    crate::activity::EVENT_ACTIVITY,
    crate::deliverable::EVENT_DELIVERABLE,
    crate::tasks::EVENT_TASK_CREATED,
    crate::tasks::EVENT_TASK_QUEUED,
    crate::tasks::EVENT_TASK_UPDATED,
    crate::tasks::EVENT_TASK_LIFECYCLE,
    crate::tasks::EVENT_TASK_FINISHED,
    crate::tasks::EVENT_TASK_CANCELLED,
    crate::tasks::EVENT_TASK_OWNER_CHANGED,
    crate::progress::EVENT_PROGRESS,
    crate::workers::EVENT_WORKER_PAIRED,
    crate::workers::EVENT_WORKER_ROTATED,
    crate::workers::EVENT_WORKER_REVOKED,
    crate::workers::EVENT_WORKER_APPROVED,
    crate::workers::EVENT_WORKER_UPDATED,
    crate::workers::EVENT_WORKER_INVENTORY_REPORTED,
    crate::workers::EVENT_WORKER_PRESENCE,
    crate::space::EVENT_SPACE_CHANGED,
    crate::settings::EVENT_SECURITY_TRUST_UPDATED,
    crate::archive::EVENT_ARCHIVE,
    crate::reports::EVENT_CANCEL_REPORTED,
    crate::admin::EVENT_ADMIN_CREDENTIAL_ISSUED,
    crate::admin::EVENT_ADMIN_CREDENTIAL_REVOKED,
    crate::admin::EVENT_ADMIN_WEB_TOKEN_CHANGED,
    crate::capability::EVENT_CAPABILITY_CHANGED,
    crate::inbox::EVENT_INBOX_CHANGED,
    crate::schedules::EVENT_SCHEDULE_CHANGED,
];

pub(crate) fn invalidation(kind: &str, payload: Value, created_at_ms: i64) -> HubEventEnvelope {
    HubEventEnvelope {
        kind: kind.to_owned(),
        payload,
        created_at_ms,
    }
}
