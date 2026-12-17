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
//! `preferredWorkerId`, then a Worker whose Hub-stored `roles` include `preferredRole`,
//! then a Worker whose reported inventory includes `preferredExecutorKind`, then plain
//! Worker-ID order. A preference never blocks a claim: an unanswered hint rotates to the
//! next eligible Worker in ID order and wraps around while the Task stays queued.
//!
//! The bounded scan itself also advances: each pass reads the next page of queued Tasks in
//! stable `(created_at_ms, id)` order, starting after the last Task the previous pass
//! reached, and wraps to the oldest page once the queue is exhausted. A Task beyond the first
//! page is therefore reached by later passes instead of being starved behind an ineligible
//! prefix. Per-pass work stays bounded to [`WAKEUP_SCAN_LIMIT`] Tasks. At each wrap the loop
//! forgets every Task the completed sweep did not find queued.
//!
//! A refused `(task, worker)` pair receives no further hint until the next Context change
//! signal; the following claim measures the Context again. The loop never measures a Context
//! itself, and all of this state lives in memory only.

use std::collections::{HashMap, HashSet};
use std::sync::PoisonError;
use std::time::{Duration, Instant};

use tokio::task::JoinHandle;

use crate::state::{now_ms, HubState};
use crate::ws::build_hub_frame;
use protocol::{
    HubWakeupPayload, PromptScope, TaskCursor, TaskDefinition, TaskId, WorkerId, WorkerWireKind,
};
use store::inventory::SchedulingWorker;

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
    /// Resume strictly after this Task; `None` starts at the oldest queued Task.
    after: Option<TaskCursor>,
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
        self.absorb(std::mem::take(&mut *signals(state)));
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
                .filter(|worker| allowed.contains(&worker.worker_id))
                .collect();
            let hints = self.tasks.entry(task_id.clone()).or_default();
            let Some(worker) = hints.next_worker(&eligible_workers, &definition) else {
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

    /// Apply drained signals. A Context change wins over refusals drained with it, so a
    /// refusal measured before the change costs at most one more claim attempt.
    fn absorb(&mut self, signals: WakeupSignals) {
        let sweep = self.sweep;
        for (task_id, worker_id) in signals.refused {
            self.tasks
                .entry(task_id)
                .or_insert_with(|| TaskHints {
                    sweep,
                    ..TaskHints::default()
                })
                .refused
                .insert(worker_id);
        }
        if signals.context_changed {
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
    fn advance(&mut self, next: Option<TaskCursor>) {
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

/// The first Worker to hint: an exact `preferredWorkerId`, else a `roles` match for
/// `preferredRole`, else a reported-inventory match for `preferredExecutorKind`, else the
/// first eligible Worker in ID order.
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
mod tests {
    use super::*;
    use protocol::{ExecutorKind, WorkerInventory};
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
            request_wakeup(&state);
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

    fn worker(id: &str) -> SchedulingWorker {
        SchedulingWorker {
            worker_id: WorkerId::new(id),
            inventory: Some(WorkerInventory {
                slots: 1,
                capabilities: Vec::new(),
                executors: vec![ExecutorKind::Process.into()],
                os_family: None,
            }),
            roles: Vec::new(),
        }
    }

    fn definition() -> TaskDefinition {
        serde_json::from_str(r#"{"title":"t","prompt":"p"}"#).unwrap()
    }

    fn ids(eligible: &[&SchedulingWorker]) -> Vec<String> {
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
            os_family: None,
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
            os_family: None,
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
            os_family: None,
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
            os_family: None,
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
            os_family: None,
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

    /// A named Prompt write neither sets the scoped-change signal nor clears refused pairs;
    /// a scoped Prompt write still does both.
    #[test]
    fn named_prompt_writes_preserve_claim_refusals_and_scoped_writes_clear_them() {
        let (_home, state) = test_state();
        let workers = [worker("00000000000A0000"), worker("00000000000B0000")];
        let task = TaskId::new("0000000000000001");
        context_refused(&state, &task, &workers[0].worker_id);
        let mut scheduler = Scheduler::default();
        scheduler.absorb(std::mem::take(&mut *signals(&state)));

        prompt_changed(&state, "review");
        {
            let pending = signals(&state);
            assert!(
                !pending.context_changed,
                "named Prompt set a Context change"
            );
        }
        scheduler.absorb(std::mem::take(&mut *signals(&state)));
        let refs: Vec<&SchedulingWorker> = workers.iter().collect();
        assert_eq!(
            scheduler.tasks[&task]
                .next_worker(&refs, &definition())
                .map(|worker| worker.worker_id.clone()),
            Some(workers[1].worker_id.clone()),
            "named Prompt edit must not re-hint the refused Worker first"
        );

        prompt_changed(&state, "hub");
        assert!(
            signals(&state).context_changed,
            "scoped Prompt signals change"
        );
        scheduler.absorb(std::mem::take(&mut *signals(&state)));
        assert_eq!(
            scheduler.tasks[&task]
                .next_worker(&refs, &definition())
                .map(|worker| worker.worker_id.clone()),
            Some(workers[0].worker_id.clone()),
            "scoped Prompt edit clears the refusal"
        );
        assert_eq!(scheduler.tasks[&task].refused.len(), 0);
    }

    /// A refused pair is skipped, even as the first choice, until a Context change signal;
    /// the change wins over a refusal drained in the same pass.
    #[test]
    fn a_refused_pair_is_skipped_until_the_context_changes() {
        let workers = [worker("00000000000A0000"), worker("00000000000B0000")];
        let task = TaskId::new("0000000000000001");
        let mut scheduler = Scheduler::default();
        let refuse = |refused: bool, changed: bool| WakeupSignals {
            refused: refused
                .then(|| (task.clone(), workers[0].worker_id.clone()))
                .into_iter()
                .collect(),
            context_changed: changed,
        };
        let chosen = |scheduler: &Scheduler| {
            let refs: Vec<&SchedulingWorker> = workers.iter().collect();
            scheduler.tasks[&task]
                .next_worker(&refs, &definition())
                .map(|worker| worker.worker_id.to_string())
        };

        scheduler.absorb(refuse(true, false));
        assert_eq!(chosen(&scheduler).as_deref(), Some("00000000000B0000"));
        scheduler.absorb(refuse(false, true));
        assert_eq!(chosen(&scheduler).as_deref(), Some("00000000000A0000"));
        scheduler.absorb(refuse(true, true));
        assert_eq!(chosen(&scheduler).as_deref(), Some("00000000000A0000"));
    }

    /// A Task hinted within the interval is not hinted again; a stale hint rotates on.
    #[test]
    fn a_recent_hint_is_not_repeated() {
        let workers = [worker("00000000000A0000"), worker("00000000000B0000")];
        let mut hints = TaskHints {
            last: Some((workers[0].worker_id.clone(), Instant::now())),
            ..TaskHints::default()
        };
        let refs: Vec<&SchedulingWorker> = workers.iter().collect();
        assert!(hints.next_worker(&refs, &definition()).is_none());
        hints.last = Some((workers[0].worker_id.clone(), Instant::now() - HINT_INTERVAL));
        assert_eq!(
            hints.next_worker(&refs, &definition()).unwrap().worker_id,
            workers[1].worker_id
        );
    }

    /// Mid-sweep pages keep every Task's state; a wrap forgets only Tasks the completed
    /// sweep did not find queued, including off-page Tasks that left the queue.
    #[test]
    fn a_wrap_forgets_only_tasks_the_sweep_did_not_find() {
        let first = TaskId::new("0000000000000001");
        let second = TaskId::new("0000000000000002");
        let cursor = TaskCursor {
            created_at_ms: 1,
            id: first.clone(),
        };
        let mut scheduler = Scheduler::default();
        scheduler.visit([&first]);
        scheduler.advance(Some(cursor.clone()));
        assert_eq!(scheduler.after, Some(cursor));
        scheduler.visit([&second]);
        scheduler.advance(None);
        assert_eq!(scheduler.after, None);
        assert_eq!(
            scheduler.tasks.len(),
            2,
            "both were queued during the sweep"
        );

        // The next sweep finds only the second Task queued.
        scheduler.visit([&second]);
        scheduler.advance(None);
        assert!(!scheduler.tasks.contains_key(&first));
        assert!(scheduler.tasks.contains_key(&second));
    }
}
