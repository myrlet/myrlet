//! Notify one eligible Worker at a time about each scanned queued Task.
//!
//! One background loop ([`spawn_wakeup_loop`]) owns every piece of scheduling state: the scan
//! position, the per-Task hint rotation, and the refused-Context marks. Other paths only
//! signal it: [`request_wakeup`] requests a coalesced pass, [`context_refused`] reports a
//! claim refused with `ContextSnapshotTooLarge`, [`prompt_changed`] reports a scoped Prompt edit,
//! and [`context_changed`] reports a Task edit that may change a Context size. A hint is only
//! an optimization; the claim transaction remains the final eligibility guard.
//!
//! The first hint for a Task honors the soft routing preferences in this order:
//! `preferredWorkerId`, then a Worker whose reported inventory includes
//! `preferredExecutorKind`, then plain Worker-ID order. A preference never blocks a claim: an unanswered hint rotates to the
//! next eligible Worker in ID order and wraps around while the Task stays queued.
//!
//! The bounded scan itself also advances: each pass reads the next page of queued Tasks in
//! claim order (`priority DESC, created_at_ms ASC, id ASC`), starting after the last Task the
//! previous pass reached, and wraps to the first page once the queue is exhausted. A Task
//! beyond the first page is therefore reached by later passes instead of being starved behind
//! an ineligible prefix, and a higher priority Task is hinted before lower priority ones.
//! When a created, released, or reprioritized Task now sorts at or before the resume cursor,
//! the next pass rewinds to the head of the claim order instead of letting it wait for wrap.
//! Per-pass work stays bounded to [`WAKEUP_SCAN_LIMIT`] Tasks. At each wrap the loop forgets
//! every Task the completed sweep did not find queued.
//!
//! A refused `(task, worker)` pair receives no further hint until the next Context change
//! signal; the following claim measures the Context again. The loop never measures a Context
//! itself, and all of this state lives in memory only.
//!
//! Hint fan-out is bounded per Worker. A pass sends at most a Worker's snapshot free-Slot
//! count of hints to it, and a full Worker is only ever hinted its highest-priority
//! claimable queued Task, so a lower-priority hint cannot arrive behind a dropped
//! higher-priority one when a Slot frees. A confirmed Finish release clears that Worker's
//! hint throttle while preserving its round-robin rotation position, and rewinds the scan
//! cursor only when that Worker's highest-priority claimable Task sorts at or before the
//! cursor.

use std::collections::{HashMap, HashSet};
use std::sync::PoisonError;
use std::time::{Duration, Instant};

use tokio::task::JoinHandle;

use crate::state::{now_ms, HubState};
use crate::ws::build_hub_frame;
use protocol::{HubWakeupPayload, PromptScope, TaskDefinition, TaskId, WorkerId, WorkerWireKind};
use store::inventory::SchedulingWorker;
use store::reads::{QueuedCursor, QueuedPage};

const WAKEUP_SCAN_LIMIT: usize = 100;
const WAKEUP_INTERVAL: Duration = Duration::from_secs(1);
/// Re-send one hint to the same Worker no more often than this.
const HINT_INTERVAL: Duration = Duration::from_secs(1);

/// Signals other paths leave for the wakeup loop, drained at the start of each pass.
#[derive(Debug, Default)]
pub(crate) struct WakeupSignals {
    /// Claims refused because the complete Context exceeded the budget.
    refused: HashSet<(TaskId, WorkerId)>,
    /// A Prompt or Task edit may have changed a Context size since the last pass.
    context_changed: bool,
    /// Tasks whose queue membership or claim-order position may have changed (created,
    /// queued, or edited). A changed Task that is now queued at or before the scan cursor
    /// rewinds the next pass to the head of the claim order.
    queued_changed: HashSet<TaskId>,
    /// Workers whose confirmed Finish released a claim; the next pass clears their busy
    /// coverage and throttle and rechecks whether their claim-order head was already passed.
    released_workers: HashSet<WorkerId>,
}

/// Request one coalesced wakeup pass.
pub(crate) fn request_wakeup(state: &HubState) {
    state.wakeup_notify.notify_one();
}

/// Stop hinting `task_id` to `worker_id` until the next Context change.
pub(crate) fn context_refused(state: &HubState, task_id: &TaskId, worker_id: &WorkerId) {
    signals(state)
        .refused
        .insert((task_id.clone(), worker_id.clone()));
}

/// Record that `task_id` may have entered the queue or moved within the claim order, so the
/// next pass can rewind when it now sorts at or before the resume cursor.
pub(crate) fn queued_task_changed(state: &HubState, task_id: TaskId) {
    signals(state).queued_changed.insert(task_id);
}

/// A confirmed Finish released a claim for `worker_id`; wake the loop and record the Worker
/// so its busy coverage and throttle can be refreshed from its claim-order head.
pub(crate) fn slot_released(state: &HubState, worker_id: &WorkerId) {
    signals(state).released_workers.insert(worker_id.clone());
}

/// A Task edit may have changed a Context: hint refused pairs again.
pub(crate) fn context_changed(state: &HubState) {
    signals(state).context_changed = true;
    request_wakeup(state);
}

/// A scoped Prompt write may have changed a Context; a named Prompt never enters any claim
/// snapshot, so editing or deleting one keeps refusal marks and wakeup scheduling unchanged.
pub(crate) fn prompt_changed(state: &HubState, prompt_id: &str) {
    if !matches!(PromptScope::parse(prompt_id), Some(PromptScope::Named(_))) {
        context_changed(state);
    }
}

fn signals(state: &HubState) -> std::sync::MutexGuard<'_, WakeupSignals> {
    state
        .wakeup_signals
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Scheduling state owned by the wakeup loop alone.
#[derive(Debug, Default)]
struct Scheduler {
    /// Resume strictly after this queued position; `None` starts at the first queued Task.
    after: Option<QueuedCursor>,
    /// Number of completed sweeps over the queue.
    sweep: u64,
    tasks: HashMap<TaskId, TaskHints>,
}

/// Per-Task hint state.
#[derive(Debug, Default)]
struct TaskHints {
    /// The last sweep that found this Task queued.
    sweep: u64,
    /// The Worker hinted last; preserves round-robin rotation independent of throttling.
    last_worker: Option<WorkerId>,
    /// When the last hint was sent; cleared selectively without resetting rotation.
    last_hint_at: Option<Instant>,
    /// Workers whose claim was refused as oversized since the last Context change.
    refused: HashSet<WorkerId>,
}

impl Scheduler {
    async fn pass(&mut self, state: &HubState) {
        let signals = std::mem::take(&mut *signals(state));
        let released = signals.released_workers.clone();
        let _ = self
            .rewind_if_reordered(state, &signals.queued_changed)
            .await;
        self.absorb(signals);
        let workers = match state.store.scheduling_workers(state.online_map()).await {
            Ok(workers) => workers,
            Err(error) => {
                tracing::warn!(%error, "could not read worker inventory");
                return;
            }
        };
        if workers.is_empty() {
            return;
        }
        let online = state.online_map();
        self.apply_slot_releases(state, &released, &workers, &online)
            .await;
        // A full Worker is only ever hinted its highest-priority claimable queued Task, so
        // a lower-priority hint can never be accepted after a higher one is dropped while
        // its Slots are occupied. The authoritative head is recomputed each pass.
        let mut busy_head: HashMap<WorkerId, TaskId> = HashMap::new();
        for worker in workers.iter().filter(|worker| !worker.has_free_slot()) {
            let ids = match state
                .store
                .claimable_for_worker(worker.worker_id.clone(), WAKEUP_SCAN_LIMIT, online.clone())
                .await
            {
                Ok(ids) => ids,
                Err(error) => {
                    tracing::warn!(%error, "could not read full Worker's claimable head");
                    continue;
                }
            };
            if let Some(head) = ids.into_iter().find(|task_id| {
                !self
                    .tasks
                    .get(task_id)
                    .is_some_and(|hints| hints.refused.contains(&worker.worker_id))
            }) {
                busy_head.insert(worker.worker_id.clone(), head);
            }
        }
        let page = match state
            .store
            .list_queued_tasks(self.after.clone(), WAKEUP_SCAN_LIMIT)
            .await
        {
            Ok(page) => page,
            Err(error) => {
                tracing::warn!(%error, "could not scan queued tasks");
                return;
            }
        };
        self.visit(page.tasks.iter().map(|(id, _)| id));
        // Snapshot the free-Slot capacity each Worker may be hinted within this pass. A
        // Worker receives at most this many distinct hints per pass, so a claim/release
        // between two hint deliveries cannot let a lower-priority hint be accepted behind a
        // higher-priority one that was dropped while every Slot was full.
        let mut remaining: HashMap<WorkerId, u64> = workers
            .iter()
            .filter(|worker| worker.has_free_slot())
            .map(|worker| (worker.worker_id.clone(), worker.free_slots()))
            .collect();
        let mut space_workers: HashMap<protocol::SpaceId, HashSet<WorkerId>> = HashMap::new();
        let mut deferred = false;
        let mut resume_after: Option<QueuedCursor> = None;
        let mut previous = self.after.clone();
        let QueuedPage {
            tasks,
            positions,
            next,
        } = page;
        for ((task_id, definition), position) in tasks.into_iter().zip(positions) {
            if state.is_shutting_down() {
                return;
            }
            if !space_workers.contains_key(&definition.space_id) {
                match state
                    .store
                    .workers_with_space_access(
                        definition.space_id.clone(),
                        protocol::SpaceAccessLevel::Collaborate,
                    )
                    .await
                {
                    Ok(allowed) => {
                        space_workers.insert(definition.space_id.clone(), allowed);
                    }
                    Err(error) => {
                        tracing::warn!(%error, "could not read Space grants");
                        continue;
                    }
                }
            }
            let allowed = &space_workers[&definition.space_id];
            let hints = self.tasks.entry(task_id.clone()).or_default();
            let mut candidates: Vec<&SchedulingWorker> = Vec::new();
            let mut free_eligible = false;
            for worker in &workers {
                if !allowed.contains(&worker.worker_id)
                    || !worker.supports(&definition)
                    || hints.refused.contains(&worker.worker_id)
                {
                    continue;
                }
                if worker.has_free_slot() {
                    free_eligible = true;
                    if remaining.get(&worker.worker_id).copied().unwrap_or(0) > 0 {
                        candidates.push(worker);
                    }
                } else if busy_head.get(&worker.worker_id) == Some(&task_id) {
                    candidates.push(worker);
                }
            }
            let has_free_candidate = candidates.iter().any(|worker| worker.has_free_slot());
            let choice = hints.next_worker(&candidates, &definition);
            if let Some(worker) = choice {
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
                    hints.record_hint(worker.worker_id.clone());
                    if worker.has_free_slot() {
                        if let Some(budget) = remaining.get_mut(&worker.worker_id) {
                            *budget = budget.saturating_sub(1);
                        }
                    }
                }
            }
            if free_eligible && !has_free_candidate {
                if !deferred {
                    deferred = true;
                    resume_after = previous.clone();
                }
            } else {
                previous = Some(position);
            }
        }
        if deferred {
            self.after = resume_after;
        } else {
            self.advance(next);
        }
    }

    /// Apply confirmed Finish releases: clear each released Worker's hint throttle while
    /// keeping its rotation position, and rewind the scan only when that freed Worker's
    /// highest-priority claimable Task sorts at or before the current cursor.
    async fn apply_slot_releases(
        &mut self,
        state: &HubState,
        released: &HashSet<WorkerId>,
        workers: &[SchedulingWorker],
        online: &HashSet<WorkerId>,
    ) {
        if released.is_empty() {
            return;
        }
        for hints in self.tasks.values_mut() {
            if hints
                .last_worker
                .as_ref()
                .is_some_and(|worker_id| released.contains(worker_id))
            {
                hints.last_hint_at = None;
            }
        }
        for worker_id in released {
            if self.after.is_none() {
                continue;
            }
            let has_capacity = workers
                .iter()
                .any(|worker| &worker.worker_id == worker_id && worker.has_free_slot());
            if !has_capacity {
                continue;
            }
            let ids = match state
                .store
                .claimable_for_worker(worker_id.clone(), WAKEUP_SCAN_LIMIT, online.clone())
                .await
            {
                Ok(ids) => ids,
                Err(error) => {
                    tracing::warn!(%error, "could not read released Worker's claimable head");
                    continue;
                }
            };
            let candidate = ids.into_iter().find(|task_id| {
                !self
                    .tasks
                    .get(task_id)
                    .is_some_and(|hints| hints.refused.contains(worker_id))
            });
            let Some(candidate) = candidate else {
                continue;
            };
            let positions = match state.store.queued_positions(vec![candidate]).await {
                Ok(positions) => positions,
                Err(error) => {
                    tracing::warn!(%error, "could not read released Worker's head position");
                    continue;
                }
            };
            let Some(position) = positions.first() else {
                continue;
            };
            if let Some(after) = &self.after {
                if claim_order_at_or_before(position, after) {
                    self.after = None;
                }
            }
        }
    }

    /// Restart the scan at the head of the claim order when a Task that was created,
    /// released, or reprioritized since the last pass is queued at or before the resume
    /// cursor. A Task that sorts after the cursor is reached by the ordinary continuation.
    /// Returns whether the cursor was rewound.
    async fn rewind_if_reordered(&mut self, state: &HubState, changed: &HashSet<TaskId>) -> bool {
        let Some(after) = self.after.clone() else {
            return false;
        };
        if changed.is_empty() {
            return false;
        }
        let ids: Vec<TaskId> = changed.iter().cloned().collect();
        let positions = match state.store.queued_positions(ids).await {
            Ok(positions) => positions,
            Err(error) => {
                tracing::warn!(%error, "could not read changed queued Task positions");
                return false;
            }
        };
        if positions
            .iter()
            .any(|position| claim_order_at_or_before(position, &after))
        {
            self.after = None;
            true
        } else {
            false
        }
    }

    /// Apply drained signals. A Context change wins over refusals drained with it, so a
    /// refusal measured before the change costs at most one more claim attempt.
    fn absorb(&mut self, signals: WakeupSignals) {
        let WakeupSignals {
            refused,
            context_changed,
            queued_changed: _,
            released_workers: _,
        } = signals;
        let sweep = self.sweep;
        for (task_id, worker_id) in refused {
            self.tasks
                .entry(task_id)
                .or_insert_with(|| TaskHints {
                    sweep,
                    ..TaskHints::default()
                })
                .refused
                .insert(worker_id);
        }
        if context_changed {
            for hints in self.tasks.values_mut() {
                hints.refused.clear();
            }
        }
    }

    /// Record that the current sweep found these Tasks queued.
    fn visit<'a>(&mut self, scanned: impl IntoIterator<Item = &'a TaskId>) {
        let sweep = self.sweep;
        for task_id in scanned {
            self.tasks.entry(task_id.clone()).or_default().sweep = sweep;
        }
    }

    /// Resume after `next`, or wrap once the queue is exhausted and forget every Task the
    /// completed sweep did not find queued.
    fn advance(&mut self, next: Option<QueuedCursor>) {
        if next.is_some() {
            self.after = next;
            return;
        }
        self.after = None;
        let sweep = self.sweep;
        self.tasks.retain(|_, hints| hints.sweep == sweep);
        self.sweep += 1;
    }
}

/// Whether `position` sorts at or before `cursor` in the claim scan order
/// `(priority DESC, created_at_ms ASC, id ASC)`.
fn claim_order_at_or_before(position: &QueuedCursor, cursor: &QueuedCursor) -> bool {
    position.priority_rank > cursor.priority_rank
        || (position.priority_rank == cursor.priority_rank
            && (position.created_at_ms < cursor.created_at_ms
                || (position.created_at_ms == cursor.created_at_ms && position.id <= cursor.id)))
}

impl TaskHints {
    /// Whether a hint was sent to this Task less than [`HINT_INTERVAL`] ago.
    fn throttled(&self) -> bool {
        self.last_hint_at
            .is_some_and(|sent| sent.elapsed() < HINT_INTERVAL)
    }

    /// Record a sent hint; `last_worker` carries round-robin position independently of the
    /// timer that [`throttled`](Self::throttled) reads.
    fn record_hint(&mut self, worker_id: WorkerId) {
        self.last_worker = Some(worker_id);
        self.last_hint_at = Some(Instant::now());
    }

    /// The Worker to hint now, if any: the first choice for a Task never hinted, else the
    /// next eligible Worker after the last one, at most once per [`HINT_INTERVAL`].
    fn next_worker<'a>(
        &self,
        workers: &[&'a SchedulingWorker],
        definition: &TaskDefinition,
    ) -> Option<&'a SchedulingWorker> {
        if self.throttled() {
            return None;
        }
        let eligible: Vec<&SchedulingWorker> = workers
            .iter()
            .copied()
            .filter(|worker| {
                worker.supports(definition) && !self.refused.contains(&worker.worker_id)
            })
            .collect();
        let index = match &self.last_worker {
            Some(previous) => next_in_rotation(&eligible, previous)?,
            None => first_choice(&eligible, definition),
        };
        eligible.get(index).copied()
    }
}

/// The first Worker to hint: an exact `preferredWorkerId`, else a reported-inventory
/// match for `preferredExecutorKind`, else the first eligible Worker in ID order.
fn first_choice(eligible: &[&SchedulingWorker], definition: &TaskDefinition) -> usize {
    let routing = &definition.routing;
    if let Some(preferred) = &routing.preferred_worker_id {
        if let Some(index) = eligible
            .iter()
            .position(|worker| &worker.worker_id == preferred)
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
fn next_in_rotation(eligible: &[&SchedulingWorker], previous: &WorkerId) -> Option<usize> {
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

/// Wait for the next scheduled tick or a coalesced command wakeup.
async fn wait_for_wakeup(state: &HubState, ticker: &mut tokio::time::Interval) {
    tokio::select! {
        _ = ticker.tick() => {}
        _ = state.wakeup_notify.notified() => {}
    }
}

/// Run the one wakeup loop: retry unanswered hints while their Tasks remain queued.
#[doc(hidden)]
pub fn spawn_wakeup_loop(state: &HubState) -> JoinHandle<()> {
    let state = state.clone();
    tokio::spawn(async move {
        let mut scheduler = Scheduler::default();
        let mut ticker = tokio::time::interval(WAKEUP_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            wait_for_wakeup(&state, &mut ticker).await;
            if state.is_shutting_down() {
                return;
            }
            scheduler.pass(&state).await;
        }
    })
}

#[cfg(test)]
mod tests;
