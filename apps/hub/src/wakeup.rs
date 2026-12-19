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
//! A Worker whose active claims fill its reported `slots` is busy: in one pass it is
//! offered at most the highest-priority eligible queued Task, and lower-priority Tasks are
//! held back rather than fanned out behind it. When a confirmed Finish releases the claim,
//! the next pass rewinds to the head of the claim order (and clears hint throttling), so
//! the freed Slot selects the highest-priority queued Task instead of accepting a
//! lower-priority hint that arrived behind a dropped one.

use std::collections::{HashMap, HashSet};
use std::sync::PoisonError;
use std::time::{Duration, Instant};

use tokio::task::JoinHandle;

use crate::state::{now_ms, HubState};
use crate::ws::build_hub_frame;
use protocol::{HubWakeupPayload, PromptScope, TaskDefinition, TaskId, WorkerId, WorkerWireKind};
use store::inventory::SchedulingWorker;
use store::reads::QueuedCursor;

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
    /// A claim was released by a confirmed Finish; the next pass restarts at the head of
    /// the claim order so the freed Slot selects the highest-priority queued Task.
    slot_released: bool,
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

/// A confirmed Finish released a Slot; restart the next scan at the head of the claim order
/// so the freed capacity is offered the highest-priority queued Task first.
pub(crate) fn slot_released(state: &HubState) {
    signals(state).slot_released = true;
    request_wakeup(state);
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
    /// The Worker hinted last, and when.
    last: Option<(WorkerId, Instant)>,
    /// Workers whose claim was refused as oversized since the last Context change.
    refused: HashSet<WorkerId>,
}

impl Scheduler {
    async fn pass(&mut self, state: &HubState) {
        let signals = std::mem::take(&mut *signals(state));
        if signals.slot_released {
            self.after = None;
            // A released Slot must offer the head of the claim order first, not skip it
            // because a busy-period hint was sent less than one hint interval ago.
            for hints in self.tasks.values_mut() {
                hints.last = None;
            }
        }
        self.rewind_if_reordered(state, &signals.queued_changed)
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
        self.advance(page.next);
        let mut space_workers: HashMap<protocol::SpaceId, HashSet<WorkerId>> = HashMap::new();
        // Busy Workers (every configured Slot already has an active claim) receive at most
        // the highest-priority eligible Task from one pass. Lower-priority Tasks are held
        // back while a higher-priority one is queued for the same Worker, so an earlier
        // hint cannot be dropped while busy and a later lower-priority hint accepted after
        // the Slot frees. The Task order remains the Hub's claim order.
        let mut busy_covered: HashSet<WorkerId> = HashSet::new();
        for (task_id, definition) in page.tasks {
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
            let eligible_workers: Vec<&SchedulingWorker> = workers
                .iter()
                .filter(|worker| {
                    allowed.contains(&worker.worker_id) && !busy_covered.contains(&worker.worker_id)
                })
                .collect();
            let hints = self.tasks.entry(task_id.clone()).or_default();
            let choice = hints.next_worker(&eligible_workers, &definition);
            for worker in &eligible_workers {
                if !worker.has_free_slot()
                    && worker.supports(&definition)
                    && !hints.refused.contains(&worker.worker_id)
                {
                    busy_covered.insert(worker.worker_id.clone());
                }
            }
            let Some(worker) = choice else {
                continue;
            };
            let payload = HubWakeupPayload { task_id };
            if let Some(frame) = build_hub_frame(
                WorkerWireKind::HubWakeup,
                &worker.worker_id,
                now_ms(),
                payload,
            ) {
                let _ = state.send_to_worker(&worker.worker_id, frame);
                hints.last = Some((worker.worker_id.clone(), Instant::now()));
            }
        }
    }

    /// Restart the scan at the head of the claim order when a Task that was created,
    /// released, or reprioritized since the last pass is queued at or before the resume
    /// cursor. A Task that sorts after the cursor is reached by the ordinary continuation.
    async fn rewind_if_reordered(&mut self, state: &HubState, changed: &HashSet<TaskId>) {
        let Some(after) = self.after.clone() else {
            return;
        };
        if changed.is_empty() {
            return;
        }
        let ids: Vec<TaskId> = changed.iter().cloned().collect();
        let positions = match state.store.queued_positions(ids).await {
            Ok(positions) => positions,
            Err(error) => {
                tracing::warn!(%error, "could not read changed queued Task positions");
                return;
            }
        };
        if positions
            .iter()
            .any(|position| claim_order_at_or_before(position, &after))
        {
            self.after = None;
        }
    }

    /// Apply drained signals. A Context change wins over refusals drained with it, so a
    /// refusal measured before the change costs at most one more claim attempt.
    fn absorb(&mut self, signals: WakeupSignals) {
        let WakeupSignals {
            refused,
            context_changed,
            queued_changed: _,
            slot_released: _,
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
    /// The Worker to hint now, if any: the first choice for a Task never hinted, else the
    /// next eligible Worker after the last one, at most once per [`HINT_INTERVAL`].
    fn next_worker<'a>(
        &self,
        workers: &[&'a SchedulingWorker],
        definition: &TaskDefinition,
    ) -> Option<&'a SchedulingWorker> {
        if self
            .last
            .as_ref()
            .is_some_and(|(_, sent)| sent.elapsed() < HINT_INTERVAL)
        {
            return None;
        }
        let eligible: Vec<&SchedulingWorker> = workers
            .iter()
            .copied()
            .filter(|worker| {
                worker.supports(definition) && !self.refused.contains(&worker.worker_id)
            })
            .collect();
        let index = match &self.last {
            Some((previous, _)) => next_in_rotation(&eligible, previous)?,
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
