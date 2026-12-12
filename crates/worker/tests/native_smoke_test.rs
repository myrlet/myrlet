//! Real-binary smoke checks of the native Harness Adapter (ignored by default; they spend
//! model tokens). Run one with, for example:
//!
//! ```text
//! cargo test -p execution --test native_smoke_test -- --ignored --nocapture pi
//! ```
//!
//! Each launches the installed Harness from `PATH` in a temporary Task directory, delivers a
//! long-running startup prompt, appends one follow-up message, and waits for the settled
//! execution to close.
//!
//! The `*_manual_idle` checks exercise manual completion end to end on the real binary: the
//! first turn settles to idle, delayed appends run further turns in the same native Session
//! and process, and an explicit Close ends it. Run one with, for example:
//!
//! ```text
//! MYRLET_REAL_HARNESS=pi cargo test -p execution --test native_smoke_test \
//!   -- --ignored --nocapture pi_manual_idle --test-threads=1
//! ```

#![cfg(unix)]

use std::path::Path;
use std::time::{Duration, Instant};

use execution::{ExecutorAdapter, HandlingEnded, HarnessCliAdapter, HarnessKind, SubmitRequest};
use protocol::{
    ActivityData, AppendDelivery, CompletionPolicy, ControlOperation, ControlOutcome,
    ExecutionState, LifecyclePhase, LifecycleScope, MessageRole, RunEndOutcome, TaskControlPayload,
    TaskDefinition, TaskId,
};
use tokio::sync::mpsc;

mod support;

const PROMPT: &str =
    "Count from 1 to 300, one number per line, with no other text. Do not use any tools.";

fn append(id: &str, message: &str) -> TaskControlPayload {
    TaskControlPayload {
        task_id: TaskId::new("32YQH2PWA21JHMMV"),
        request_id: id.to_owned(),
        operation: ControlOperation::Append,
        message: Some(message.to_owned()),
        delivery: Some(AppendDelivery::FollowUp),
    }
}

fn events_len(dir: &Path) -> u64 {
    std::fs::metadata(dir.join("events.jsonl")).map_or(0, |meta| meta.len())
}

async fn smoke(kind: HarnessKind) {
    let temp = tempfile::tempdir().unwrap();
    let task_dir = support::tasks_dir(temp.path()).join("32YQH2PWA21JHMMV");
    protocol::ensure_private_dir(&task_dir).unwrap();
    let model = std::env::var("MYRLET_SMOKE_MODEL").ok();
    let task: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Smoke",
        "prompt": PROMPT,
        "execution": {"preferredModel": model, "timeoutSeconds": 300},
    }))
    .unwrap();
    let adapter = HarnessCliAdapter::new(kind, None);
    let (on_exit, mut exited) = mpsc::channel::<HandlingEnded>(4);
    let started = Instant::now();
    let execution_ref = adapter
        .submit(
            SubmitRequest {
                task_id: TaskId::new("32YQH2PWA21JHMMV"),
                task,
                task_dir: task_dir.clone(),
                executor_kind: kind.executor_kind(),
                startup_prompt: PROMPT.to_owned(),
                hub_url: None,
                hub_ca_file: None,
            },
            on_exit,
        )
        .await
        .expect("submit");
    eprintln!(
        "[{kind:?}] submitted in {:?}: {execution_ref}",
        started.elapsed()
    );

    // Let the turn produce output before appending.
    let deadline = Instant::now() + Duration::from_secs(90);
    while events_len(&task_dir) < 4_000 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    eprintln!(
        "[{kind:?}] events before append: {} bytes",
        events_len(&task_dir)
    );
    let append = adapter
        .control(
            &execution_ref,
            &append("smoke-append", "Finally reply with only the word DONE."),
        )
        .await;
    eprintln!("[{kind:?}] append: {append:?}");

    let end = tokio::time::timeout(Duration::from_secs(240), exited.recv())
        .await
        .expect("handling ends")
        .expect("end event");
    eprintln!(
        "[{kind:?}] HandlingEnded after {:?}: {}",
        started.elapsed(),
        end.execution_ref
    );
    let events = std::fs::read_to_string(task_dir.join("events.jsonl")).unwrap_or_default();
    let stderr = std::fs::read_to_string(task_dir.join("stderr.log")).unwrap_or_default();
    eprintln!(
        "[{kind:?}] events.jsonl {} bytes, {} records; DONE seen: {}; stderr {} bytes",
        events.len(),
        events.lines().count(),
        events.contains("DONE"),
        stderr.len()
    );
    for line in events
        .lines()
        .rev()
        .take(3)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        eprintln!(
            "[{kind:?}] tail: {}",
            line.chars().take(300).collect::<String>()
        );
    }
    assert_eq!(end.execution_ref, execution_ref);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "spends model tokens on the installed Pi"]
async fn pi() {
    smoke(HarnessKind::Pi).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "spends model tokens on the installed Claude Code"]
async fn claude() {
    smoke(HarnessKind::Claude).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "spends model tokens on the installed Codex"]
async fn codex() {
    smoke(HarnessKind::Codex).await;
}

fn manual_append(id: &str, message: &str) -> TaskControlPayload {
    TaskControlPayload {
        task_id: TaskId::new("32YQH2PWA21JHMMV"),
        request_id: id.to_owned(),
        operation: ControlOperation::Append,
        message: Some(message.to_owned()),
        delivery: Some(AppendDelivery::FollowUp),
    }
}

fn close(task_id: &TaskId) -> TaskControlPayload {
    TaskControlPayload {
        task_id: task_id.clone(),
        request_id: "smoke-close".to_owned(),
        operation: ControlOperation::Close,
        message: None,
        delivery: None,
    }
}

/// Wait until the adapter observes the execution as idle, or panic after `limit`.
async fn wait_idle(adapter: &HarnessCliAdapter, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(240);
    loop {
        if adapter
            .execution_states(&|_| false)
            .iter()
            .any(|(_, state)| *state == ExecutionState::Idle)
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what} to reach idle"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Manual completion on a real Harness: settle, idle, delayed Appends run further turns in
/// the same native Session and process, and only Close ends the execution.
#[allow(clippy::too_many_lines)]
async fn manual_idle(kind: HarnessKind) {
    let temp = tempfile::tempdir().unwrap();
    let task_id = TaskId::new("32YQH2PWA21JHMMV");
    let task_dir = support::tasks_dir(temp.path()).join(task_id.as_str());
    protocol::ensure_private_dir(&task_dir).unwrap();
    let model = std::env::var("MYRLET_SMOKE_MODEL").ok();
    let task: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Manual idle",
        "prompt": "Reply with one short sentence.",
        "execution": { "preferredModel": model, "timeoutSeconds": 900,
                       "completionPolicy": CompletionPolicy::Manual },
    }))
    .unwrap();
    let adapter = HarnessCliAdapter::new(kind, None);
    let (on_exit, mut exited) = mpsc::channel::<HandlingEnded>(4);
    let started = Instant::now();
    // A fixed token lets a later turn prove it read the earlier native conversation.
    let token = "PINEAPPLE42";
    let execution_ref = adapter
        .submit(
            SubmitRequest {
                task_id: task_id.clone(),
                task,
                task_dir: task_dir.clone(),
                executor_kind: kind.executor_kind(),
                startup_prompt: format!(
                    "Remember the token {token}. Reply with one short sentence. Do not use any tools."
                ),
                hub_url: None,
                hub_ca_file: None,
            },
            on_exit,
        )
        .await
        .expect("submit");
    eprintln!("[{kind:?}] manual submit in {:?}", started.elapsed());

    wait_idle(&adapter, "the first turn").await;
    eprintln!("[{kind:?}] first turn idle at {:?}", started.elapsed());

    // Turn two reads the earlier conversation back: it must return the startup token.
    let reply = adapter
        .control(
            &execution_ref,
            &manual_append("smoke-recall", "Reply with only the token I gave you."),
        )
        .await;
    assert_eq!(
        reply.outcome,
        ControlOutcome::Accepted,
        "{kind:?}: {reply:?}"
    );
    wait_idle(&adapter, "turn two").await;
    // Parse the captured stdout with this Harness's own parser rather than searching the raw
    // file: only a parsed assistant message item can prove the second turn produced output.
    let recall = parsed_timeline(&task_dir, kind);
    assert!(
        !recall.session_id.is_empty(),
        "{kind:?}: the Harness reported a native Session identity after turn one"
    );
    assert!(
        recall.turns.len() >= 2,
        "{kind:?}: turn one and the appended recall turn are both parsed: {:?}",
        recall.turn_starts
    );
    let turn_two = &recall.turns[1];
    if turn_two.assistant_text.is_empty() && recall.provider_failure.is_some() {
        // An external provider failure (for example revoked credentials) means the turn ran
        // but the model never answered. Report the prerequisite instead of a misleading
        // "the Harness did not recall" failure.
        panic!(
            "{kind:?}: verification blocked by the provider: {:?}",
            recall.provider_failure
        );
    }
    assert!(
        turn_two.assistant_text.contains(token),
        "{kind:?}: turn two's parsed assistant output read the earlier native conversation \
         (assistant: {:?})",
        turn_two.assistant_text
    );
    eprintln!(
        "[{kind:?}] turn 2 (recall) idle at {:?}; assistant {:?}",
        started.elapsed(),
        turn_two.assistant_text
    );

    // A deliberate idle interval: no turn runs and no keepalive work appears.
    let before = events_len(&task_dir);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(
        events_len(&task_dir),
        before,
        "{kind:?}: an idle interval starts no new native work"
    );

    // Turn three on the same native Session and process.
    let reply = adapter
        .control(
            &execution_ref,
            &manual_append("smoke-third", "Now say the word THIRD."),
        )
        .await;
    assert_eq!(
        reply.outcome,
        ControlOutcome::Accepted,
        "{kind:?}: {reply:?}"
    );
    wait_idle(&adapter, "turn three").await;
    eprintln!("[{kind:?}] turn 3 idle at {:?}", started.elapsed());

    // Exactly one bootstrap: the startup prompt appears once and the later turns are the
    // only other prompts, all on the same native Session observed earlier. Parse the whole
    // capture with the matching Harness parser; a substring search could match the startup
    // prompt or the first turn, and `None == None` could pass for a missing identity.
    let final_timeline = parsed_timeline(&task_dir, kind);
    let first_session = recall.session_id.clone();
    let final_session = final_timeline.session_id.clone();
    assert!(
        !first_session.is_empty(),
        "{kind:?}: the Harness reported a native Session identity after turn one"
    );
    assert_eq!(
        final_session, first_session,
        "{kind:?}: one nonempty native Session identity across all turns"
    );
    let expected_turns = match kind {
        // Codex emits `turn/started` for the startup prompt and `turn/completed` for every
        // turn, so the startup turn has a start record but no parsed end record.
        HarnessKind::Codex => 3,
        // Claude re-emits `system/init` per turn and Pi emits `agent_start` per turn;
        // every projected turn has a start and (from the terminal record) an end.
        HarnessKind::Claude | HarnessKind::Pi => 3,
    };
    assert_eq!(
        final_timeline.turns.len(),
        expected_turns,
        "{kind:?}: parsed turn-start boundaries: {:?}",
        final_timeline.turn_starts
    );
    for (index, turn) in final_timeline.turns.iter().enumerate() {
        assert!(
            !turn.assistant_text.is_empty(),
            "{kind:?}: turn {index} produced parsed assistant output"
        );
    }
    // Turn three answered the appended THIRD prompt on the same Session.
    assert!(
        final_timeline.turns[2].assistant_text.contains("THIRD"),
        "{kind:?}: turn three's parsed assistant output: {:?}",
        final_timeline.turns[2].assistant_text
    );
    // The stream ended with a parsed terminal record, so the final turn has an outcome.
    assert!(
        final_timeline.final_outcome.is_some(),
        "{kind:?}: the final turn produced a parsed terminal record"
    );
    eprintln!(
        "[{kind:?}] parsed: session {final_session:?}, {} turns, {:?} items, outcome {:?}",
        final_timeline.turns.len(),
        final_timeline.items,
        final_timeline.final_outcome
    );

    // The native process is still the submitted one until Close.
    let closed = adapter.control(&execution_ref, &close(&task_id)).await;
    assert_eq!(
        closed.outcome,
        ControlOutcome::Accepted,
        "{kind:?}: {closed:?}"
    );
    let end = tokio::time::timeout(Duration::from_secs(120), exited.recv())
        .await
        .expect("handling ends after Close")
        .expect("end event");
    assert_eq!(end.execution_ref, execution_ref);
    let events = std::fs::read_to_string(task_dir.join("events.jsonl")).unwrap_or_default();
    eprintln!(
        "[{kind:?}] closed after {:?}; events.jsonl {} bytes, {} records",
        started.elapsed(),
        events.len(),
        events.lines().count()
    );
}

/// One turn as the matching Harness parser projects it.
struct ParsedTurn {
    /// Assistant text items of the turn, in `seq` order.
    assistant_text: String,
}

/// Everything the matching Harness parser projects from the capture.
struct ParsedTimeline {
    turns: Vec<ParsedTurn>,
    /// Every parsed turn-start boundary, for evidence.
    turn_starts: Vec<u64>,
    /// Parsed Activity item count.
    items: usize,
    /// The native Session identity the parser reported, empty when none was observed.
    session_id: String,
    /// The first native provider-error observation, if the Harness reported one.
    provider_failure: Option<String>,
    final_outcome: Option<RunEndOutcome>,
}

/// Parse the whole capture with the Harness's own parser and group items into turns.
///
/// A turn begins at its parsed `lifecycle/turn/start` item and owns every later item until the
/// next start; the startup prompt is not an Activity item, so turn one is the first real turn.
fn parsed_timeline(task_dir: &Path, kind: HarnessKind) -> ParsedTimeline {
    let events = std::fs::read_to_string(task_dir.join("events.jsonl")).unwrap_or_default();
    let mut parser = execution::ActivityParser::new(kind);
    let mut projected = Vec::new();
    for line in events.lines() {
        projected.extend(parser.push_line(line));
    }
    projected.extend(parser.finish());
    let facts = parser.facts();
    let session_id = facts.session_id.clone().unwrap_or_default();
    let final_outcome = facts.end_outcome;

    let mut turns: Vec<ParsedTurn> = Vec::new();
    let mut turn_starts = Vec::new();
    let mut items = 0_usize;
    let mut seq = 0_u64;
    let mut provider_failure = None;
    for item in projected {
        let execution::Projected::Item(item) = item else {
            continue;
        };
        if provider_failure.is_none() {
            if let ActivityData::Error(data) = &item.data {
                provider_failure = Some(data.text.clone());
            }
        }
        if let ActivityData::Lifecycle(data) = &item.data {
            if data.scope == LifecycleScope::Turn && data.phase == LifecyclePhase::Start {
                turn_starts.push(seq);
                turns.push(ParsedTurn {
                    assistant_text: String::new(),
                });
            }
        }
        if let (ActivityData::Message(data), Some(turn)) = (&item.data, turns.last_mut()) {
            if data.role == MessageRole::Assistant {
                turn.assistant_text.push_str(&data.text);
                turn.assistant_text.push('\n');
            }
        }
        items += 1;
        seq += 1;
    }
    ParsedTimeline {
        turns,
        turn_starts,
        items,
        session_id,
        provider_failure,
        final_outcome,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "spends model tokens on the installed Pi"]
async fn pi_manual_idle() {
    if !selected("pi") {
        return;
    }
    manual_idle(HarnessKind::Pi).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "spends model tokens on the installed Claude Code"]
async fn claude_manual_idle() {
    if !selected("claude") {
        return;
    }
    manual_idle(HarnessKind::Claude).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "spends model tokens on the installed Codex"]
async fn codex_manual_idle() {
    if !selected("codex") {
        return;
    }
    manual_idle(HarnessKind::Codex).await;
}

/// Whether `kind` is named by `MYRLET_REAL_HARNESS` (all kinds when unset).
fn selected(kind: &str) -> bool {
    std::env::var("MYRLET_REAL_HARNESS")
        .map(|value| value.split(',').any(|name| name.trim() == kind))
        .unwrap_or(true)
}
