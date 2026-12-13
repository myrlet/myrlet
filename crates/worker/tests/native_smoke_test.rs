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
    // Capture turn one's evidence immediately: identity and a successful terminal record.
    let after_one = parsed_timeline(&task_dir, kind);
    check_provider_block(&after_one, kind);
    assert!(
        !after_one.session_id.is_empty(),
        "{kind:?}: turn one reported a native Session identity"
    );
    // The native identity is read straight from the provider's own record, not only the
    // parser's pinned fact (Claude `system/init`, Codex `thread/started`, Pi `get_state`).
    assert_eq!(
        after_one.native_session_id, after_one.session_id,
        "{kind:?}: the provider-native identity matches the parsed Session"
    );
    assert!(
        !after_one.native_session_id.is_empty(),
        "{kind:?}: the provider record carries a nonempty Session identity"
    );
    assert_eq!(
        after_one.turns.len(),
        1,
        "{kind:?}: exactly turn one is parsed so far: {:?}",
        after_one.turn_starts
    );
    assert!(
        !after_one.turns[0].assistant_text.is_empty(),
        "{kind:?}: turn one produced assistant output"
    );
    assert_eq!(
        after_one.turns[0].terminal,
        Some(TurnTerminal::Completed),
        "{kind:?}: turn one ended in a successful native terminal state"
    );
    eprintln!(
        "[{kind:?}] first turn idle at {:?}; session {:?}",
        started.elapsed(),
        after_one.session_id
    );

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
    // Parse with this Harness's own parser rather than searching the raw file: only a parsed
    // assistant message item can prove the second turn produced output.
    let after_two = parsed_timeline(&task_dir, kind);
    check_provider_block(&after_two, kind);
    assert_eq!(
        after_two.session_id, after_one.session_id,
        "{kind:?}: turns one and two share one nonempty native Session"
    );
    assert_eq!(
        after_two.turns.len(),
        2,
        "{kind:?}: turn two's own start is parsed: {:?}",
        after_two.turn_starts
    );
    let turn_two = &after_two.turns[1];
    assert!(
        turn_two.assistant_text.contains(token),
        "{kind:?}: turn two's parsed assistant output read the earlier native conversation \
         (assistant: {:?})",
        turn_two.assistant_text
    );
    assert_eq!(
        turn_two.terminal,
        Some(TurnTerminal::Completed),
        "{kind:?}: turn two ended successfully"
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

    // Parse the whole capture with the matching Harness parser; a substring search could
    // match the startup prompt or the first turn, and `None == None` could pass for a
    // missing identity.
    let final_timeline = parsed_timeline(&task_dir, kind);
    check_provider_block(&final_timeline, kind);
    assert_eq!(
        final_timeline.session_id, after_one.session_id,
        "{kind:?}: one nonempty native Session identity across all three turns"
    );
    assert_eq!(
        final_timeline.turns.len(),
        3,
        "{kind:?}: three turn starts: {:?}",
        final_timeline.turn_starts
    );
    for (index, turn) in final_timeline.turns.iter().enumerate() {
        assert!(
            !turn.assistant_text.is_empty(),
            "{kind:?}: turn {index} produced parsed assistant output"
        );
        assert_eq!(
            turn.terminal,
            Some(TurnTerminal::Completed),
            "{kind:?}: turn {index} ended in a successful native terminal state"
        );
    }
    // Turn three answered the appended THIRD prompt on the same Session.
    assert!(
        final_timeline.turns[2].assistant_text.contains("THIRD"),
        "{kind:?}: turn three's parsed assistant output: {:?}",
        final_timeline.turns[2].assistant_text
    );
    // The final turn's success is the run outcome; a Failed or Interrupted outcome is not a
    // successful acceptance.
    assert_eq!(
        final_timeline.outcome_at_end(),
        Some(TurnTerminal::Completed),
        "{kind:?}: the final turn ended successfully"
    );
    eprintln!(
        "[{kind:?}] parsed: session {:?}, {} turns {:?}, {} items, outcome {:?}",
        final_timeline.session_id,
        final_timeline.turns.len(),
        final_timeline.terminals(),
        final_timeline.items,
        final_timeline.outcome_at_end()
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

/// How one native turn ended, from its own parsed terminal record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TurnTerminal {
    Completed,
    Failed,
    Interrupted,
}

/// One turn as the matching Harness parser projects it.
struct ParsedTurn {
    /// Assistant text items of the turn, in `seq` order.
    assistant_text: String,
    /// The turn's own terminal record, when the parser projected one for it.
    terminal: Option<TurnTerminal>,
}

/// Everything the matching Harness parser projects from the capture.
struct ParsedTimeline {
    turns: Vec<ParsedTurn>,
    /// Every parsed turn-start boundary, for evidence.
    turn_starts: Vec<u64>,
    /// Parsed Activity item count.
    items: usize,
    /// The parser's native Session identity, empty when none was observed.
    session_id: String,
    /// A native Session identity read straight from the provider record, empty when none was
    /// observed.
    native_session_id: String,
    /// The first native provider-error observation, if the Harness reported one.
    provider_failure: Option<String>,
    /// The parser's final-turn outcome, if any terminal record was observed.
    final_outcome: Option<RunEndOutcome>,
}

impl ParsedTimeline {
    /// The final turn's successful terminal state, or `None` when it did not complete.
    fn outcome_at_end(&self) -> Option<TurnTerminal> {
        match self.final_outcome {
            Some(RunEndOutcome::Completed) => Some(TurnTerminal::Completed),
            Some(RunEndOutcome::Failed) => Some(TurnTerminal::Failed),
            Some(RunEndOutcome::Interrupted) => Some(TurnTerminal::Interrupted),
            None => None,
        }
    }

    fn terminals(&self) -> Vec<Option<TurnTerminal>> {
        self.turns.iter().map(|turn| turn.terminal).collect()
    }
}

/// Report a provider failure instead of a misleading acceptance failure.
fn check_provider_block(timeline: &ParsedTimeline, kind: HarnessKind) {
    if let Some(failure) = &timeline.provider_failure {
        panic!("{kind:?}: verification blocked by the provider: {failure:?}");
    }
}

/// The provider record that carries this Harness's native Session identity, read directly
/// rather than through the parser's pinned fact.
///
/// Claude: the first `system/init.session_id`. Codex: `thread/started.params.thread.id`. Pi:
/// the one-time `get_state` reply's `data.sessionId`.
fn native_session_from_records(events: &str, kind: HarnessKind) -> String {
    for line in events.lines() {
        let Ok(record) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let found = match kind {
            HarnessKind::Claude => record
                .get("session_id")
                .and_then(serde_json::Value::as_str)
                .filter(|_| record["type"] == "system" && record["subtype"] == "init"),
            HarnessKind::Codex => record["params"]["thread"]["id"].as_str(),
            HarnessKind::Pi => record["data"]["sessionId"]
                .as_str()
                .filter(|_| record["type"] == "response" && record["command"] == "get_state"),
        };
        if let Some(session) = found {
            return session.to_owned();
        }
    }
    String::new()
}

/// Map one parsed terminal value to a [`TurnTerminal`].
fn terminal_from(stop_reason: Option<&str>, aborted: Option<bool>) -> TurnTerminal {
    if aborted == Some(true) {
        return TurnTerminal::Interrupted;
    }
    match stop_reason {
        Some("failed") | Some("error") | Some("api_error") => TurnTerminal::Failed,
        Some("interrupted") | Some("aborted") => TurnTerminal::Interrupted,
        _ => TurnTerminal::Completed,
    }
}

/// Parse the whole capture with the Harness's own parser and group items into turns.
///
/// A turn begins at its parsed `lifecycle/turn/start` item and owns every later item until the
/// next start; the startup prompt is not an Activity item, so turn one is the first real turn.
/// Each turn records the terminal evidence observed before the next turn opens: a
/// `lifecycle/turn/end` (Claude `result`, Codex `turn/completed`) or an `agent/settled`
/// (Pi `agent_settled`, which is per run and therefore ends the open turn).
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
    let native_session_id = native_session_from_records(&events, kind);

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
        match &item.data {
            ActivityData::Lifecycle(data)
                if data.scope == LifecycleScope::Turn && data.phase == LifecyclePhase::Start =>
            {
                turn_starts.push(seq);
                turns.push(ParsedTurn {
                    assistant_text: String::new(),
                    terminal: None,
                });
            }
            ActivityData::Lifecycle(data)
                if data.scope == LifecycleScope::Turn && data.phase == LifecyclePhase::End =>
            {
                if let Some(turn) = turns.last_mut() {
                    turn.terminal = Some(terminal_from(data.stop_reason.as_deref(), data.aborted));
                }
            }
            ActivityData::Lifecycle(data)
                if data.scope == LifecycleScope::Agent && data.phase == LifecyclePhase::Settled =>
            {
                if let Some(turn) = turns.last_mut().filter(|turn| turn.terminal.is_none()) {
                    // Pi ends its run per turn: settlement is this open turn's terminal record.
                    turn.terminal = Some(terminal_from(None, data.aborted));
                }
            }
            ActivityData::Message(data) => {
                if let (MessageRole::Assistant, Some(turn)) = (data.role, turns.last_mut()) {
                    turn.assistant_text.push_str(&data.text);
                    turn.assistant_text.push('\n');
                }
            }
            _ => {}
        }
        items += 1;
        seq += 1;
    }
    ParsedTimeline {
        turns,
        turn_starts,
        items,
        session_id,
        native_session_id,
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
