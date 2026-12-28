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
//! Every Worker is only offered its authoritative highest-priority claimable queued Task,
//! recomputed from the whole queue each pass; a throttled or unresolved higher-priority
//! Task therefore suppresses lower ones for that Worker across passes, and one Worker's
//! exhausted capacity never changes the global scan cursor. Heads outside the current
//! bounded scan page are offered directly each pass, so a Worker's head is reached without
//! rewinding pagination and a confirmed Finish release only clears that Worker's hint
//! throttle while preserving its round-robin rotation position.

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
    /// Workers whose confirmed Finish released a claim; the next pass clears their hint
    /// throttle so a re-offered head is not held back by the interval.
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

/// A confirmed Finish released a claim for `worker_id`; record the Worker so the next pass
/// can clear its hint throttle. The caller requests the pass.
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
        self.rewind_if_reordered(state, &signals.queued_changed)
            .await;
        self.absorb(signals);
        self.apply_slot_releases(&released);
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
        // Every Worker is only ever offered its authoritative highest-priority claimable
        // queued Task. The head is recomputed from the whole queue each pass, so a throttled
        // or unresolved higher-priority Task suppresses all lower ones for that Worker across
        // passes, and one Worker's backlog never hides another Worker's head.
        let mut worker_heads: HashMap<WorkerId, TaskId> = HashMap::new();
        for worker in &workers {
            let mut after: Option<QueuedCursor> = None;
            loop {
                let page = match state
                    .store
                    .claimable_for_worker_page(
                        worker.worker_id.clone(),
                        after.clone(),
                        WAKEUP_SCAN_LIMIT,
                        online.clone(),
                    )
                    .await
                {
                    Ok(page) => page,
                    Err(error) => {
                        tracing::warn!(%error, "could not read Worker's claimable head");
                        break;
                    }
                };
                if let Some(head) = page.tasks.into_iter().find(|task_id| {
                    !self
                        .tasks
                        .get(task_id)
                        .is_some_and(|hints| hints.refused.contains(&worker.worker_id))
                }) {
                    worker_heads.insert(worker.worker_id.clone(), head);
                    break;
                }
                match page.next {
                    Some(next) => after = Some(next),
                    None => break,
                }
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
        let visited: HashSet<TaskId> = page.tasks.iter().map(|(id, _)| id.clone()).collect();
        let next = page.next;
        let mut space_workers: HashMap<protocol::SpaceId, HashSet<WorkerId>> = HashMap::new();
        for (task_id, definition) in page.tasks {
            if state.is_shutting_down() {
                return;
            }
            self.offer_task(
                state,
                &task_id,
                &definition,
                &workers,
                &worker_heads,
                &mut space_workers,
            )
            .await;
        }
        // Heads outside the current bounded scan page are offered directly, so a later-page
        // head is reached immediately and a released Worker's head needs no global cursor
        // rewind. The global scan cursor still advances through its page for pagination.
        let mut extra_heads: Vec<TaskId> = worker_heads
            .values()
            .filter(|task_id| !visited.contains(*task_id))
            .cloned()
            .collect();
        extra_heads.sort();
        extra_heads.dedup();
        if !extra_heads.is_empty() {
            let mut positions = match state.store.queued_positions(extra_heads).await {
                Ok(positions) => positions,
                Err(error) => {
                    tracing::warn!(%error, "could not read extra head Task positions");
                    Vec::new()
                }
            };
            positions.sort_by(|a, b| {
                b.priority_rank
                    .cmp(&a.priority_rank)
                    .then(a.created_at_ms.cmp(&b.created_at_ms))
                    .then(a.id.as_str().cmp(b.id.as_str()))
            });
            for position in positions {
                if state.is_shutting_down() {
                    return;
                }
                let task_id = position.id;
                let definition = match state.store.queued_task_definition(task_id.clone()).await {
                    Ok(Some(definition)) => definition,
                    Ok(None) => continue,
                    Err(error) => {
                        tracing::warn!(%error, "could not read extra head Task definition");
                        continue;
                    }
                };
                self.visit(std::iter::once(&task_id));
                self.offer_task(
                    state,
                    &task_id,
                    &definition,
                    &workers,
                    &worker_heads,
                    &mut space_workers,
                )
                .await;
            }
        }
        self.advance(next);
    }

    /// Offer one queued Task to the Workers for which it is the authoritative head.
    async fn offer_task(
        &mut self,
        state: &HubState,
        task_id: &TaskId,
        definition: &TaskDefinition,
        workers: &[SchedulingWorker],
        worker_heads: &HashMap<WorkerId, TaskId>,
        space_workers: &mut HashMap<protocol::SpaceId, HashSet<WorkerId>>,
    ) {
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
                    return;
                }
            }
        }
        let allowed = &space_workers[&definition.space_id];
        let hints = self.tasks.entry(task_id.clone()).or_default();
        let candidates: Vec<&SchedulingWorker> = workers
            .iter()
            .filter(|worker| {
                worker_heads.get(&worker.worker_id) == Some(task_id)
                    && allowed.contains(&worker.worker_id)
                    && worker.supports(definition)
                    && !hints.refused.contains(&worker.worker_id)
            })
            .collect();
        // A full outbound queue is not a delivered hint. Try the rotation until one
        // Worker accepts the frame. Only that Worker advances the round-robin position.
        // If every candidate rejects the frame, back off one interval and leave the
        // rotation where it was so the same Worker is retried instead of being skipped.
        let order: Vec<WorkerId> = hints
            .hint_order(&candidates, definition)
            .into_iter()
            .map(|worker| worker.worker_id.clone())
            .collect();
        if order.is_empty() {
            return;
        }
        let payload = HubWakeupPayload {
            task_id: task_id.clone(),
        };
        for worker_id in &order {
            let Some(frame) = build_hub_frame(
                WorkerWireKind::HubWakeup,
                worker_id,
                now_ms(),
                payload.clone(),
            ) else {
                continue;
            };
            if state.send_to_worker(worker_id, frame) {
                self.tasks
                    .get_mut(task_id)
                    .expect("hint state exists")
                    .record_hint(worker_id.clone());
                return;
            }
        }
        self.tasks
            .get_mut(task_id)
            .expect("hint state exists")
            .backoff_failed_delivery();
    }

    /// A confirmed Finish release clears only hint throttles pointing at the released
    /// Worker, preserving round-robin rotation and the global scan cursor.
    fn apply_slot_releases(&mut self, released: &HashSet<WorkerId>) {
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

    /// Every candidate rejected the frame. Throttle retries without moving the rotation,
    /// so a later pass starts at the same Worker instead of treating the failure as a hint.
    fn backoff_failed_delivery(&mut self) {
        self.last_hint_at = Some(Instant::now());
    }

    /// Eligible Workers in hint order, or empty when this Task is inside [`HINT_INTERVAL`].
    ///
    /// The first element is the Worker [`next_worker`](Self::next_worker) would choose.
    /// The rest continue in ID order and wrap, so a full outbound queue can fail over to
    /// the next eligible Worker in the same pass.
    fn hint_order<'a>(
        &self,
        workers: &[&'a SchedulingWorker],
        definition: &TaskDefinition,
    ) -> Vec<&'a SchedulingWorker> {
        if self.throttled() {
            return Vec::new();
        }
        let eligible: Vec<&SchedulingWorker> = workers
            .iter()
            .copied()
            .filter(|worker| {
                worker.supports(definition) && !self.refused.contains(&worker.worker_id)
            })
            .collect();
        if eligible.is_empty() {
            return Vec::new();
        }
        let start = match &self.last_worker {
            Some(previous) => next_in_rotation(&eligible, previous).unwrap_or(0),
            None => first_choice(&eligible, definition),
        };
        let start = start.min(eligible.len() - 1);
        eligible[start..]
            .iter()
            .chain(eligible[..start].iter())
            .copied()
            .collect()
    }

    /// The Worker to hint now, if any: the first choice for a Task never hinted, else the
    /// next eligible Worker after the last one, at most once per [`HINT_INTERVAL`].
    #[cfg(test)]
    fn next_worker<'a>(
        &self,
        workers: &[&'a SchedulingWorker],
        definition: &TaskDefinition,
    ) -> Option<&'a SchedulingWorker> {
        self.hint_order(workers, definition).into_iter().next()
    }
}

/// The first Worker to hint: an exact `preferredWorkerId`, else a reported-inventory
/// match for `preferredExecutorName`, else `preferredExecutorKind`, else the first eligible
/// Worker in ID order.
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
    if let Some(name) = &routing.preferred_executor_name {
        if let Some(index) = eligible.iter().position(|worker| {
            worker
                .inventory
                .as_ref()
                .is_some_and(|inventory| inventory.named_acp_executor(name).is_some())
        }) {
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
