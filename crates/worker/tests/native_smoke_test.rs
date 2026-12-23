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
    ActivityData, CompletionPolicy, ControlOperation, ControlOutcome, LifecyclePhase,
    LifecycleScope, MessageRole, RunEndOutcome, TaskControlPayload, TaskDefinition, TaskId,
};
use tokio::sync::mpsc;

mod support;

const PROMPT: &str =
    "Count from 1 to 300, one number per line, with no other text. Do not use any tools.";

fn append(id: &str, message: &str) -> TaskControlPayload {
    TaskControlPayload {
        task_id: TaskId::new("32YQH2PWA21JHMMV").unwrap(),
        request_id: id.to_owned(),
        operation: ControlOperation::Append,
        message: Some(message.to_owned()),
        after_round: None,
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
                task_id: TaskId::new("32YQH2PWA21JHMMV").unwrap(),
                task,
                task_dir: task_dir.clone(),
                startup_prompt: PROMPT.to_owned(),
                hub_url: None,
                hub_ca_file: None,
                lifecycle: support::lifecycle(),
                activity_boundaries: None,
                on_spawn: None,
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
        task_id: TaskId::new("32YQH2PWA21JHMMV").unwrap(),
        request_id: id.to_owned(),
        operation: ControlOperation::Append,
        message: Some(message.to_owned()),
        after_round: None,
    }
}

fn close(task_id: &TaskId) -> TaskControlPayload {
    TaskControlPayload {
        task_id: task_id.clone(),
        request_id: "smoke-close".to_owned(),
        operation: ControlOperation::Close,
        message: None,
        after_round: None,
    }
}

/// Observe the adapter's own Round signals while acknowledging each as persisted.
fn lifecycle_observer() -> (
    execution::LifecycleSender,
    tokio::sync::mpsc::UnboundedReceiver<protocol::LifecycleEvent>,
) {
    let (tx, mut signals) = tokio::sync::mpsc::unbounded_channel::<execution::RoundSignal>();
    let (events, rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(signal) = signals.recv().await {
            let _ = events.send(signal.event.clone());
            let _ = signal.persisted.send(());
        }
    });
    (tx, rx)
}

/// Wait until the adapter itself reports that `round` settled. Reading the native tail alone
/// cannot prove the serialized machine has drained its work and become usable idle.
async fn wait_round_settled(
    events: &mut tokio::sync::mpsc::UnboundedReceiver<protocol::LifecycleEvent>,
    round: u32,
) {
    tokio::time::timeout(Duration::from_secs(240), async {
        while let Some(event) = events.recv().await {
            if matches!(
                event,
                protocol::LifecycleEvent::Settle { round_number, .. } if round_number == round
            ) {
                return;
            }
        }
        panic!("the adapter lifecycle ended before Round {round} settled");
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for Round {round} to settle"));
}

/// Send one idle-continuation Append guarded by the Round the caller observed settled.
async fn append_idle(
    adapter: &HarnessCliAdapter,
    execution_ref: &protocol::ExecutionRef,
    prefix: &str,
    prior: u32,
    message: &str,
) -> protocol::ControlAnswer {
    let mut request = manual_append(&format!("{prefix}-{prior}"), message);
    request.after_round = Some(prior);
    adapter.control(execution_ref, &request).await
}

/// Poll the matching parser until it has observed at least `turns` native turns and the latest
/// one has terminal evidence. The adapter accepted a later continuation, so the earlier turns'
/// bytes are complete.
async fn wait_turns(task_dir: &Path, kind: HarnessKind, turns: usize) -> ParsedTimeline {
    let deadline = Instant::now() + Duration::from_secs(240);
    loop {
        let timeline = parsed_timeline(task_dir, kind);
        if timeline.turns.len() >= turns
            && timeline
                .turns
                .last()
                .is_some_and(|turn| turn.terminal.is_some())
        {
            return timeline;
        }
        assert!(
            Instant::now() < deadline,
            "{kind:?}: timed out waiting for {turns} turns; saw {}",
            timeline.turns.len()
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Manual completion on a real Harness: settle, idle, delayed Appends run further turns in
/// the same native Session and process, and only Close ends the execution.
#[allow(clippy::too_many_lines)]
async fn manual_idle(kind: HarnessKind) {
    let temp = tempfile::tempdir().unwrap();
    let task_id = TaskId::new("32YQH2PWA21JHMMV").unwrap();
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
    let (lifecycle, mut round_events) = lifecycle_observer();
    let (on_exit, mut exited) = mpsc::channel::<HandlingEnded>(4);
    let started = Instant::now();
    // A fixed codeword lets a later turn prove it read the earlier native conversation.
    let token = "PINEAPPLE42";
    let execution_ref = adapter
        .submit(
            SubmitRequest {
                task_id: task_id.clone(),
                task,
                task_dir: task_dir.clone(),
                startup_prompt: format!(
                    "Remember the codeword {token}. Reply with one short sentence. Do not use any tools."
                ),
                hub_url: None,
                hub_ca_file: None,
                lifecycle,
                activity_boundaries: None,
                on_spawn: None,
            },
            on_exit,
        )
        .await
        .expect("submit");
    eprintln!("[{kind:?}] manual submit in {:?}", started.elapsed());

    // The first turn's terminal record and the adapter's own settlement both precede any
    // continuation. Parsing here keeps this Round's evidence from being confused with a later
    // turn in the same Session.
    wait_round_settled(&mut round_events, 1).await;
    let after_one = parsed_timeline(&task_dir, kind);
    check_provider_block(&after_one, kind);
    assert!(
        !after_one.session_id.is_empty(),
        "{kind:?}: turn one reported a native Session identity"
    );
    // The native identity is read straight from the provider's own record, not only the
    // parser's pinned fact (Claude `system/init`, Codex `thread/started`, Pi `get_state`).
    assert!(
        after_one.session_conflict.is_none(),
        "{kind:?}: conflicting native Session identities: {:?}",
        after_one.session_conflict
    );
    assert!(
        !after_one.native_session_id.is_empty(),
        "{kind:?}: the provider record carries a nonempty Session identity"
    );
    assert_eq!(
        after_one.native_session_id, after_one.session_id,
        "{kind:?}: the provider-native identity matches the parsed Session"
    );
    assert!(
        !after_one.turns.is_empty(),
        "{kind:?}: turn one is parsed: {:?}",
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

    // A settled manual execution is genuinely usable idle; the adapter's serialized signal is
    // the observation, so the continuation never races the terminal record's write.
    let recalled = append_idle(
        &adapter,
        &execution_ref,
        "smoke-recall",
        1,
        "Reply with only the codeword I gave you.",
    )
    .await;
    assert_eq!(recalled.outcome, ControlOutcome::Accepted, "{kind:?}");
    assert!(recalled.starts_round, "{kind:?}");
    assert_eq!(recalled.round_number, Some(2), "{kind:?}");

    // Turn two reads the earlier conversation back: it must return the startup codeword.
    wait_round_settled(&mut round_events, 2).await;
    // Once turn two is accepted its predecessor is durably settled; that is the only point at
    // which the first two turns' records are complete.
    let after_two = wait_turns(&task_dir, kind, 2).await;
    check_provider_block(&after_two, kind);
    assert!(
        after_two.session_conflict.is_none(),
        "{kind:?}: conflicting native Session identities: {:?}",
        after_two.session_conflict
    );
    assert_eq!(
        after_two.session_id, after_one.session_id,
        "{kind:?}: turns one and two share one nonempty native Session"
    );
    assert!(
        after_two.turns.len() >= 2,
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
    let third = append_idle(
        &adapter,
        &execution_ref,
        "smoke-third",
        2,
        "Now say the word THIRD.",
    )
    .await;
    assert_eq!(
        third.outcome,
        ControlOutcome::Accepted,
        "{kind:?}: {third:?}"
    );
    assert_eq!(third.round_number, Some(3), "{kind:?}");
    wait_round_settled(&mut round_events, 3).await;
    let final_timeline = wait_turns(&task_dir, kind, 3).await;

    // Parse the whole capture with the matching Harness parser; a substring search could
    // match the startup prompt or the first turn, and `None == None` could pass for a
    // missing identity.
    check_provider_block(&final_timeline, kind);
    assert!(
        final_timeline.session_conflict.is_none(),
        "{kind:?}: conflicting native Session identities: {:?}",
        final_timeline.session_conflict
    );
    assert_eq!(
        final_timeline.session_id, after_one.session_id,
        "{kind:?}: one nonempty native Session identity across all three turns"
    );
    assert!(
        final_timeline.turns.len() >= 3,
        "{kind:?}: three turn starts: {:?}",
        final_timeline.turn_starts
    );
    for (index, turn) in final_timeline.turns.iter().take(3).enumerate() {
        assert!(
            !turn.assistant_text.is_empty(),
            "{kind:?}: turn {index} produced parsed assistant output"
        );
        if let Some(terminal) = turn.terminal {
            assert_eq!(
                terminal,
                TurnTerminal::Completed,
                "{kind:?}: turn {index} ended in a failed or interrupted native state"
            );
        } else if kind != HarnessKind::Pi {
            panic!("{kind:?}: turn {index} has no conclusive native terminal evidence");
        }
    }
    assert_eq!(
        final_timeline.turns.last().and_then(|turn| turn.terminal),
        Some(TurnTerminal::Completed),
        "{kind:?}: the final turn ended in a successful native terminal state"
    );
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
    /// Conflicting direct identity evidence, if the capture contained more than one Session.
    session_conflict: Option<String>,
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
///
/// `None` means this capture carried no direct identity record. Multiple distinct identities
/// are an error: returning the first would hide a later conflicting Session.
fn native_session_from_records(events: &str, kind: HarnessKind) -> Result<Option<String>, String> {
    let mut identity = None;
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
            HarnessKind::Acp => record["result"]["sessionId"].as_str(),
        };
        if let Some(session) = found {
            match &identity {
                Some(previous) if previous != session => {
                    return Err(format!(
                        "conflicting native Session identities: {previous:?} and {session:?}"
                    ));
                }
                Some(_) => {}
                None => identity = Some(session.to_owned()),
            }
        }
    }
    Ok(identity)
}

/// Map one parsed terminal value to a [`TurnTerminal`].
///
/// Missing and unrecognized terminal evidence stays `None`; it is never reported as success.
fn terminal_from(
    kind: HarnessKind,
    stop_reason: Option<&str>,
    aborted: Option<bool>,
) -> Option<TurnTerminal> {
    if aborted == Some(true) {
        return Some(TurnTerminal::Interrupted);
    }
    match kind {
        HarnessKind::Claude => match stop_reason {
            Some("success" | "completed" | "end_turn") => Some(TurnTerminal::Completed),
            Some("failed" | "error" | "api_error" | "error_during_execution") => {
                Some(TurnTerminal::Failed)
            }
            Some("interrupted" | "aborted") => Some(TurnTerminal::Interrupted),
            Some(reason) if reason.starts_with("aborted") => Some(TurnTerminal::Interrupted),
            _ => None,
        },
        HarnessKind::Codex => match stop_reason {
            Some("completed") => Some(TurnTerminal::Completed),
            Some("failed") => Some(TurnTerminal::Failed),
            Some("interrupted") => Some(TurnTerminal::Interrupted),
            _ => None,
        },
        HarnessKind::Pi => match stop_reason {
            Some("stop") => Some(TurnTerminal::Completed),
            Some("error") => Some(TurnTerminal::Failed),
            Some("aborted") => Some(TurnTerminal::Interrupted),
            _ => None,
        },
        HarnessKind::Acp => match stop_reason {
            Some("end_turn" | "max_tokens" | "max_turn_requests") => Some(TurnTerminal::Completed),
            Some("refusal") => Some(TurnTerminal::Failed),
            Some("cancelled") => Some(TurnTerminal::Interrupted),
            _ => None,
        },
    }
}

/// Parse the whole capture with the Harness's own parser and group items into turns.
///
/// A turn begins at its parsed `lifecycle/turn/start` item and owns every later item until the
/// next start; the startup prompt is not an Activity item, so turn one is the first real turn.
/// Each turn records the terminal evidence observed before the next turn opens: a
/// `lifecycle/turn/end` (Claude `result`, Codex `turn/completed`). Pi's per-turn boundaries
/// carry no reason, so only its final run settlement supplies the last turn's terminal value.
fn parsed_timeline(task_dir: &Path, kind: HarnessKind) -> ParsedTimeline {
    let events = std::fs::read_to_string(task_dir.join("events.jsonl")).unwrap_or_default();
    let mut parser = execution::ActivityParser::new(kind);
    let mut projected = Vec::new();
    for line in events.lines() {
        projected.extend(parser.push_line(line));
    }
    parser.finish();
    let facts = parser.facts();
    let session_id = facts.session_id.clone().unwrap_or_default();
    let final_outcome = facts.end_outcome;
    let (native_session_id, session_conflict) = match native_session_from_records(&events, kind) {
        Ok(Some(identity)) => (identity, None),
        Ok(None) => (String::new(), None),
        Err(error) => (String::new(), Some(error)),
    };

    let mut turns: Vec<ParsedTurn> = Vec::new();
    let mut turn_starts = Vec::new();
    let items = projected.len();
    let mut provider_failure = None;
    for (seq, item) in projected.into_iter().enumerate() {
        if provider_failure.is_none() {
            if let ActivityData::Error(data) = &item.data {
                provider_failure = Some(data.text.clone());
            }
        }
        match &item.data {
            ActivityData::Lifecycle(data)
                if data.scope == LifecycleScope::Turn && data.phase == LifecyclePhase::Start =>
            {
                turn_starts.push(seq as u64);
                turns.push(ParsedTurn {
                    assistant_text: String::new(),
                    terminal: None,
                });
            }
            ActivityData::Lifecycle(data)
                if data.scope == LifecycleScope::Turn && data.phase == LifecyclePhase::End =>
            {
                if let Some(turn) = turns.last_mut() {
                    turn.terminal = terminal_from(kind, data.stop_reason.as_deref(), data.aborted);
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
    }
    if kind == HarnessKind::Pi {
        // Pi's turn boundaries carry no per-turn reason; only the final agent settlement
        // supplies a terminal value, and that value belongs to the last turn alone.
        if let Some(turn) = turns.last_mut().filter(|turn| turn.terminal.is_none()) {
            turn.terminal = match final_outcome {
                Some(RunEndOutcome::Completed) => Some(TurnTerminal::Completed),
                Some(RunEndOutcome::Failed) => Some(TurnTerminal::Failed),
                Some(RunEndOutcome::Interrupted) => Some(TurnTerminal::Interrupted),
                None => None,
            };
        }
    }
    ParsedTimeline {
        turns,
        turn_starts,
        items,
        session_id,
        native_session_id,
        session_conflict,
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
