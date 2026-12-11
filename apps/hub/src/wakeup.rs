//! Notify one eligible Worker at a time about each scanned queued Task.
//!
//! The first hint for a Task honors the soft routing preferences in this order:
//! `preferredWorkerId`, then a Worker whose Hub-stored `roles` include `preferredRole`,
//! then a Worker whose reported inventory includes `preferredExecutorKind`, then plain
//! Worker-ID order. A preference never blocks a claim: an unanswered hint rotates to the
//! next eligible Worker in ID order and wraps around while the Task stays queued.
//!
//! The bounded scan itself also advances: each pass reads the next page of queued Tasks in
//! stable `(created_at_ms, id)` order, starting after the last Task the previous pass
//! reached, and wraps to the oldest page once the queue is exhausted. A Task beyond the first
//! page is therefore reached by later passes instead of being starved behind an ineligible
//! prefix. Per-Scan work stays bounded to [`WAKEUP_SCAN_LIMIT`] Tasks.
//!
//! A claim the Hub refused with `ContextSnapshotTooLarge` marks that `(task, worker)` pair
//! oversized. The pair receives no further hint while a fresh measurement of the Context
//! that Worker would capture still exceeds the budget; once a Prompt or the Task is
//! shortened, the next pass clears the mark and hints it again. Only marked pairs are
//! re-measured, and the marks live in memory only.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use tokio::task::JoinHandle;

use crate::state::{now_ms, HubState};
use crate::ws::build_hub_frame;
use protocol::{
    HubWakeupPayload, SnapshotWorker, TaskCursor, TaskDefinition, TaskId, WorkerId, WorkerWireKind,
};
use store::StoreError;

const WAKEUP_SCAN_LIMIT: usize = 100;
const WAKEUP_INTERVAL: Duration = Duration::from_secs(1);
/// Re-send one hint to the same Worker no more often than this.
const HINT_INTERVAL: Duration = Duration::from_secs(1);

/// One in-memory cursor per scanned Task. The lock also serializes wakeup passes.
pub(crate) type WakeupRotation = tokio::sync::Mutex<HashMap<TaskId, (WorkerId, Instant)>>;

/// `(task, worker)` pairs whose claim was refused because the complete Context exceeded the
/// budget. In memory only; a restarted Hub simply measures again on the next claim.
pub(crate) type OversizedContexts = std::sync::Mutex<HashSet<(TaskId, WorkerId)>>;

/// Record one oversized refusal; `true` when the pair was not already marked, so the
/// caller logs the diagnostic once per unchanged refusal instead of on every attempt.
pub(crate) fn mark_oversized(state: &HubState, task_id: &TaskId, worker_id: &WorkerId) -> bool {
    state
        .oversized_contexts
        .lock()
        .expect("oversized-context marks")
        .insert((task_id.clone(), worker_id.clone()))
}

/// The bounded scan's position in `(created_at_ms, id)` order, held in memory (never
/// persisted) so successive passes walk the whole queue instead of the same first page.
#[derive(Debug, Default)]
pub(crate) struct WakeupScanCursor {
    /// Resume strictly after this Task; `None` starts at the oldest queued Task.
    after: Option<TaskCursor>,
    /// Task IDs seen since the last wrap, so rotation entries for Tasks that left the queue
    /// can be pruned without dropping the rotation of off-page but still-queued Tasks.
    seen: std::collections::HashSet<TaskId>,
}

impl WakeupScanCursor {
    /// The cursor for the next pass, or wrap to the oldest page once a pass exhausted the
    /// queue. A page that yielded no tasks also wraps, so a drained queue never parks the
    /// scan on a stale cursor. Returns the IDs to keep rotation for at a wrap.
    fn advance(
        &mut self,
        page_after: Option<TaskCursor>,
        scanned: impl IntoIterator<Item = TaskId>,
    ) -> Option<std::collections::HashSet<TaskId>> {
        self.seen.extend(scanned);
        if page_after.is_none() {
            self.after = None;
            Some(std::mem::take(&mut self.seen))
        } else {
            self.after = page_after;
            None
        }
    }
}

async fn wake_eligible(state: &HubState) {
    let mut cursor = state.wakeup_cursor.lock().await;
    let mut rotation = state.wakeup_rotation.lock().await;
    let page = match state
        .store
        .list_queued_tasks(cursor.after.clone(), WAKEUP_SCAN_LIMIT)
        .await
    {
        Ok(page) => page,
        Err(error) => {
            tracing::warn!(%error, "could not scan queued tasks");
            return;
        }
    };
    // Remember where this pass stopped before iterating, so an early return still advances.
    let keep = cursor.advance(
        page.next.clone(),
        page.tasks.iter().map(|(id, _)| id.clone()),
    );
    if let Some(keep) = keep {
        // A full scan wrapped: rotation state is retained for every Task the sweep found
        // queued, including Tasks on pages other than this one.
        rotation.retain(|id, _| keep.contains(id));
        state
            .oversized_contexts
            .lock()
            .expect("oversized-context marks")
            .retain(|(id, _)| keep.contains(id));
    }
    let queued = page.tasks;
    if queued.is_empty() {
        return;
    }
    let mut workers = match state.store.list_workers(state.online_map()).await {
        Ok(workers) => workers,
        Err(error) => {
            tracing::warn!(%error, "could not read worker inventory");
            return;
        }
    };
    workers.retain(SnapshotWorker::may_receive_work);
    workers.sort_unstable_by(|a, b| a.worker_id.as_str().cmp(b.worker_id.as_str()));
    for (task_id, definition) in queued {
        if state.is_shutting_down() {
            return;
        }
        let last = rotation.get(&task_id);
        if last.is_some_and(|(_, sent)| sent.elapsed() < HINT_INTERVAL) {
            continue;
        }
        let mut eligible: Vec<&SnapshotWorker> = workers
            .iter()
            .filter(|worker| can_run(worker, &definition))
            .collect();
        for worker_id in marked_oversized(state, &task_id, &eligible) {
            if !context_now_fits(state, &task_id, &worker_id, &definition).await {
                eligible.retain(|worker| worker.worker_id != worker_id);
            }
        }
        let next = match last {
            Some((id, _)) => next_in_rotation(&eligible, id),
            None => Some(first_choice(&eligible, &definition)),
        };
        let Some(worker) = next.and_then(|index| eligible.get(index)) else {
            continue;
        };
        let payload = HubWakeupPayload {
            task_id: task_id.clone(),
        };
        if let Some(frame) = build_hub_frame(
            WorkerWireKind::HubWakeup,
            &worker.worker_id,
            now_ms(),
            payload,
        ) {
            let _ = state.send_to_worker(&worker.worker_id, frame);
            rotation.insert(task_id, (worker.worker_id.clone(), Instant::now()));
        }
    }
}

/// Eligible Workers whose earlier claim of `task_id` was refused as oversized.
fn marked_oversized(
    state: &HubState,
    task_id: &TaskId,
    eligible: &[&SnapshotWorker],
) -> Vec<WorkerId> {
    let marks = state
        .oversized_contexts
        .lock()
        .expect("oversized-context marks");
    eligible
        .iter()
        .filter(|worker| marks.contains(&(task_id.clone(), worker.worker_id.clone())))
        .map(|worker| worker.worker_id.clone())
        .collect()
}

/// Re-measure one marked pair. A Context that now fits clears the mark so the pair is
/// hinted again; one that still exceeds the budget, or cannot be measured, stays skipped.
async fn context_now_fits(
    state: &HubState,
    task_id: &TaskId,
    worker_id: &WorkerId,
    definition: &TaskDefinition,
) -> bool {
    match state
        .store
        .check_claim_context(worker_id.clone(), definition.clone())
        .await
    {
        Ok(()) => {
            state
                .oversized_contexts
                .lock()
                .expect("oversized-context marks")
                .remove(&(task_id.clone(), worker_id.clone()));
            tracing::info!(
                task = %task_id,
                worker = %worker_id,
                "the Task's Context now fits the claim budget; hinting it again"
            );
            true
        }
        Err(StoreError::ContextSnapshotTooLarge { .. }) => false,
        Err(error) => {
            tracing::warn!(%error, task = %task_id, "could not re-measure an oversized Context");
            false
        }
    }
}

/// The first Worker to hint: an exact `preferredWorkerId`, else a `roles` match for
/// `preferredRole`, else a reported-inventory match for `preferredExecutorKind`, else the
/// first eligible Worker in ID order.
fn first_choice(eligible: &[&SnapshotWorker], definition: &TaskDefinition) -> usize {
    let routing = &definition.routing;
    if let Some(preferred) = &routing.preferred_worker_id {
        if let Some(index) = eligible
            .iter()
            .position(|worker| &worker.worker_id == preferred)
        {
            return index;
        }
    }
    if let Some(role) = routing.preferred_role.as_deref() {
        if let Some(index) = eligible
            .iter()
            .position(|worker| worker.roles.iter().any(|stored| stored == role))
        {
            return index;
        }
    }
    if let Some(kind) = routing.preferred_executor_kind {
        // Only a compatible kind can earn the preference: an incompatible `process`
        // preference never promotes a Worker that merely reports it.
        let policy = definition.execution.completion_policy;
        if policy.supports_executor(kind) {
            if let Some(index) = eligible.iter().position(|worker| {
                worker
                    .inventory
                    .as_ref()
                    .is_some_and(|inventory| inventory.has_executor(kind))
            }) {
                return index;
            }
        }
    }
    0
}

/// The next eligible Worker after `previous` in ID order, wrapping to the first.
///
/// The eligible list is sorted by Worker ID, so a Task nobody claimed keeps rotating
/// through every eligible Worker instead of parking on the last preference.
fn next_in_rotation(eligible: &[&SnapshotWorker], previous: &WorkerId) -> Option<usize> {
    if eligible.is_empty() {
        return None;
    }
    Some(
        eligible
            .iter()
            .position(|worker| worker.worker_id.as_str() > previous.as_str())
            .unwrap_or(0),
    )
}

pub(crate) fn spawn_wakeup(state: &HubState) {
    state.wakeup_notify.notify_one();
}

/// One bounded wakeup pass, for deterministic tests of scan progress.
#[doc(hidden)]
pub async fn wake_once(state: &HubState) {
    wake_eligible(state).await;
}

/// Wait for the next scheduled tick or a coalesced command wakeup.
async fn wait_for_wakeup(state: &HubState, ticker: &mut tokio::time::Interval) {
    tokio::select! {
        _ = ticker.tick() => {}
        _ = state.wakeup_notify.notified() => {}
    }
}

/// Retry unanswered hints while their Tasks remain queued.
#[doc(hidden)]
pub fn spawn_wakeup_loop(state: &HubState) -> JoinHandle<()> {
    let state = state.clone();
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(WAKEUP_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            wait_for_wakeup(&state, &mut ticker).await;
            if state.is_shutting_down() {
                return;
            }
            wake_eligible(&state).await;
        }
    })
}

/// Whether a Worker's latest inventory can take the Task's hard routing constraints.
fn can_run(worker: &SnapshotWorker, definition: &TaskDefinition) -> bool {
    worker
        .inventory
        .as_ref()
        .is_some_and(|inventory| definition.is_supported_by(inventory))
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::{ExecutorKind, PermissionTier, WorkerApprovalStatus, WorkerInventory};
    use std::sync::Arc;
    use store::HubStore;

    fn test_state() -> (tempfile::TempDir, HubState) {
        let home = tempfile::tempdir().unwrap();
        let config = crate::config::HubConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            home: protocol::MyrletHome::resolve(Some(home.path())).unwrap(),
            shutdown_timeout_ms: 1_000,
            ui_enabled: false,
        };
        let state = HubState::new(config, Arc::new(HubStore::open_in_memory().unwrap()));
        (home, state)
    }

    /// A burst of command notifications leaves only one pending wakeup, so the loop runs
    /// one scan for the burst rather than one scan per command.
    #[tokio::test(flavor = "current_thread")]
    async fn a_burst_of_wakeups_is_coalesced_into_one_signal() {
        let (_home, state) = test_state();
        let mut ticker = tokio::time::interval(Duration::from_secs(3600));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ticker.tick().await;

        for _ in 0..16 {
            spawn_wakeup(&state);
        }
        tokio::time::timeout(Duration::from_secs(1), wait_for_wakeup(&state, &mut ticker))
            .await
            .expect("the burst leaves one pending wakeup signal");

        let extra = tokio::time::timeout(
            Duration::from_millis(100),
            wait_for_wakeup(&state, &mut ticker),
        )
        .await;
        assert!(
            extra.is_err(),
            "the burst coalesces into a single scan signal"
        );
    }

    fn worker(id: &str) -> SnapshotWorker {
        SnapshotWorker {
            worker_id: WorkerId::new(id),
            online: true,
            revoked: false,
            approval: WorkerApprovalStatus::Approved,
            permission_tier: PermissionTier::Worker,
            last_seen_at_ms: None,
            active_tasks: 0,
            inventory: Some(WorkerInventory {
                slots: 1,
                capabilities: Vec::new(),
                executors: vec![ExecutorKind::Process.into()],
            }),
            unknown_capabilities: Vec::new(),
            name: None,
            roles: Vec::new(),
            metrics: Default::default(),
        }
    }

    fn definition() -> TaskDefinition {
        serde_json::from_str(r#"{"title":"t","prompt":"p"}"#).unwrap()
    }

    fn ids(eligible: &[&SnapshotWorker]) -> Vec<String> {
        eligible.iter().map(|w| w.worker_id.to_string()).collect()
    }

    /// The exact preferred Worker wins over role and executor-kind preferences.
    #[test]
    fn preferred_worker_id_wins_first() {
        let mut a = worker("00000000000A0000");
        a.roles = vec!["builder".into()];
        let mut b = worker("00000000000B0000");
        b.inventory = Some(WorkerInventory {
            slots: 1,
            capabilities: Vec::new(),
            executors: vec![ExecutorKind::Claude.into()],
        });
        let eligible = [&a, &b];
        let mut def = definition();
        def.routing.preferred_worker_id = Some(WorkerId::new("00000000000B0000"));
        def.routing.preferred_role = Some("builder".into());
        def.routing.preferred_executor_kind = Some(ExecutorKind::Claude);
        assert_eq!(first_choice(&eligible, &def), 1);
    }

    /// With no Worker preference, the first Worker whose stored roles include the role wins.
    #[test]
    fn preferred_role_matches_stored_roles_before_executor_kind() {
        let a = worker("00000000000A0000");
        let mut b = worker("00000000000B0000");
        b.roles = vec!["builder".into()];
        let mut c = worker("00000000000C0000");
        c.inventory = Some(WorkerInventory {
            slots: 1,
            capabilities: Vec::new(),
            executors: vec![ExecutorKind::Claude.into()],
        });
        let eligible = [&a, &b, &c];
        let mut def = definition();
        def.routing.preferred_role = Some("builder".into());
        def.routing.preferred_executor_kind = Some(ExecutorKind::Claude);
        assert_eq!(first_choice(&eligible, &def), 1);
    }

    /// An executor-kind preference applies only when no role preference matched.
    #[test]
    fn preferred_executor_kind_matches_reported_inventory() {
        let a = worker("00000000000A0000");
        let mut b = worker("00000000000B0000");
        b.inventory = Some(WorkerInventory {
            slots: 1,
            capabilities: Vec::new(),
            executors: vec![ExecutorKind::Claude.into()],
        });
        let eligible = [&a, &b];
        let mut def = definition();
        def.routing.preferred_role = Some("builder".into());
        def.routing.preferred_executor_kind = Some(ExecutorKind::Claude);
        assert_eq!(first_choice(&eligible, &def), 1);
    }

    /// Every unmatched preference degrades to the first eligible Worker in ID order.
    #[test]
    fn unmatched_preferences_fall_back_to_id_order() {
        let a = worker("00000000000A0000");
        let b = worker("00000000000B0000");
        let eligible = [&a, &b];
        assert_eq!(first_choice(&eligible, &definition()), 0);
        let mut def = definition();
        def.routing.preferred_worker_id = Some(WorkerId::new("1111111111110000"));
        assert_eq!(first_choice(&eligible, &def), 0);
    }

    /// A manual Task's incompatible `process` preference never promotes a mixed Worker over
    /// a Codex-only one: preference is only evaluated against compatible configured kinds.
    #[test]
    fn an_incompatible_preference_does_not_rank_a_manual_task() {
        let mut a = worker("00000000000A0000");
        a.inventory = Some(WorkerInventory {
            slots: 1,
            capabilities: Vec::new(),
            executors: vec![ExecutorKind::Process.into(), ExecutorKind::Pi.into()],
        });
        let b = worker("00000000000B0000");
        let mut manual = definition();
        manual.execution.completion_policy = protocol::CompletionPolicy::Manual;
        manual.routing.preferred_executor_kind = Some(ExecutorKind::Process);
        {
            let eligible = [&a, &b];
            // The raw inventory contains `process`, but the manual preference is ignored, so
            // the first eligible Worker in ID order is chosen.
            assert_eq!(first_choice(&eligible, &manual), 0);
        }
        // With a compatible preference, Pi earns the preference as usual.
        a.inventory = Some(WorkerInventory {
            slots: 1,
            capabilities: Vec::new(),
            executors: vec![ExecutorKind::Pi.into()],
        });
        manual.routing.preferred_executor_kind = Some(ExecutorKind::Pi);
        let eligible = [&a, &b];
        assert_eq!(first_choice(&eligible, &manual), 0);
    }

    /// Later hints continue in ID order and wrap, so a silent preference never blocks work.
    #[test]
    fn later_hints_rotate_in_id_order_and_wrap() {
        let a = worker("00000000000A0000");
        let b = worker("00000000000B0000");
        let c = worker("00000000000C0000");
        let eligible = [&a, &b, &c];
        assert_eq!(
            ids(&eligible),
            ["00000000000A0000", "00000000000B0000", "00000000000C0000"]
        );
        assert_eq!(next_in_rotation(&eligible, &a.worker_id), Some(1));
        assert_eq!(next_in_rotation(&eligible, &b.worker_id), Some(2));
        assert_eq!(next_in_rotation(&eligible, &c.worker_id), Some(0));
        assert_eq!(next_in_rotation(&[], &a.worker_id), None);
    }
}
