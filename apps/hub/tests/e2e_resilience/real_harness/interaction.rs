//! Native interaction against a real Harness: Pause during generation and during an active
//! tool call, Resume in the same Task, steer and follow-up Append, request-ID dedupe, and
//! a follow-up appended at turn completion.

use std::time::{Duration, Instant};

use serde_json::Value;

use super::env::{line_count, RealEnv};
use super::evidence::{settled_task_evidence, timeline_mentions, user_messages};
use super::per_harness;

pub(crate) const LONG: Duration = Duration::from_secs(300);
pub(crate) const TIMEOUT: &str = "900";

pub(crate) fn outcome(reply: &Value) -> (&str, &str) {
    (
        reply["outcome"].as_str().unwrap_or("-"),
        reply["reason"].as_str().unwrap_or("-"),
    )
}

pub(crate) fn condition(reply: &Value) -> &str {
    reply["state"]["condition"].as_str().unwrap_or("-")
}

/// The claim facts that must not change across Pause and Resume.
fn claim(task: &Value) -> (Value, Value, Value) {
    (
        task["claimedWorkerId"].clone(),
        task["slotId"].clone(),
        task["claimedAtMs"].clone(),
    )
}

/// Pause while the model streams text, hold a follow-up, dedupe request IDs, then Resume.
async fn multi_turn(kind: &'static str) {
    let env = RealEnv::start(kind, 1, "").await;
    let id = env.submit(
        "Generation",
        "Do not use any tools. Write the English words for the numbers one to three hundred, \
         one per line, with no other text.",
        &["--timeout-seconds", TIMEOUT],
    );
    // Streamed assistant output: the model is generating when the Pause lands.
    let streaming = match kind {
        "pi" => "\"text_delta\"",
        "codex" => "item/agentMessage/delta",
        _ => "\"type\":\"assistant\"",
    };
    env.wait_marker(&id, streaming, LONG);
    let claimed = claim(&env.task(&id));

    let started = Instant::now();
    let pause = env.control(&["pause", &id, "--request-id", "p-gen-1"]);
    let pause_ms = started.elapsed().as_millis();
    assert_eq!(outcome(&pause).0, "accepted", "pause: {pause}");
    if kind == "codex" {
        assert_eq!(
            outcome(&pause).1,
            "toolsMayContinue",
            "codex caveat: {pause}"
        );
    }
    assert_eq!(condition(&pause), "paused");
    let remaining = pause["state"]["waitRemainingMs"].as_i64().unwrap_or(0);
    assert!(remaining > 29 * 60 * 1000, "a 30 min wait: {pause}");
    eprintln!("[evidence] {kind}: pause during generation confirmed in {pause_ms} ms");

    // A repeated request ID answers the recorded result; a different operation is refused.
    let repeat = env.control(&["pause", &id, "--request-id", "p-gen-1"]);
    assert_eq!(
        outcome(&repeat),
        outcome(&pause),
        "recorded answer: {repeat}"
    );
    let reused = env.control(&["resume", &id, "--request-id", "p-gen-1"]);
    assert_eq!(outcome(&reused), ("rejected", "requestIdReused"));
    let again = env.control(&["pause", &id]);
    assert_eq!(outcome(&again), ("rejected", "alreadyPaused"));

    let bytes_paused = env.events(&id).len();
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(env.status(&id), "dispatched", "paused is not a Task state");
    let growth = env.events(&id).len() - bytes_paused;
    eprintln!("[evidence] {kind}: stdout grew {growth} bytes in 4 s while paused");
    assert!(
        growth < 2_000,
        "no generation while paused ({growth} bytes)"
    );

    // While paused a follow-up is held for Resume; steering is refused.
    let follow = env.control(&[
        "append",
        &id,
        "--request-id",
        "a-held-1",
        "--message",
        "Stop counting. Reply with only the word FOLLOWUP-OK.",
    ]);
    assert_eq!(
        (
            outcome(&follow).0,
            follow["delivery"].as_str(),
            outcome(&follow).1
        ),
        ("accepted", Some("followUp"), "heldByWorker"),
        "held follow-up: {follow}"
    );
    let same = env.control(&[
        "append",
        &id,
        "--request-id",
        "a-held-1",
        "--message",
        "Stop counting. Reply with only the word FOLLOWUP-OK.",
    ]);
    assert_eq!(outcome(&same), outcome(&follow), "duplicate append: {same}");
    assert_eq!(
        same["state"]["heldMessages"], 1,
        "not applied twice: {same}"
    );
    let changed = env.control(&[
        "append",
        &id,
        "--request-id",
        "a-held-1",
        "--message",
        "a different message",
    ]);
    assert_eq!(outcome(&changed), ("rejected", "requestIdReused"));
    let steer = env.control(&["append", &id, "--steer", "--message", "Hurry."]);
    let expected_steer = if kind == "claude" {
        ("unsupported", "notSupported")
    } else {
        ("rejected", "noActiveTurn")
    };
    assert_eq!(outcome(&steer), expected_steer, "steer while paused");

    let activity_before = env.task(&id)["activityCount"].as_u64().unwrap_or(0);
    let usage_before = env.task(&id)["run"]["usage"].clone();
    let resume = env.control(&[
        "resume",
        &id,
        "--request-id",
        "r-gen-1",
        "--message",
        "Then reply with only the word RESUMED-OK.",
    ]);
    assert_eq!(outcome(&resume).0, "accepted", "resume: {resume}");
    let finished = env.wait_finished(&id, LONG);
    assert_eq!(claim(&finished), claimed, "same claim after Resume");
    let items = settled_task_evidence(&env, &id).await;
    assert!(
        items.len() as u64 > activity_before,
        "Activity seq continued"
    );
    eprintln!(
        "[evidence] {kind}: usage before resume {usage_before}, after {}",
        finished["run"]["usage"]
    );
    let users = user_messages(&items);
    eprintln!("[evidence] {kind}: later user messages in Activity: {users:?}");
    for word in ["FOLLOWUP-OK", "RESUMED-OK"] {
        let sent = users.iter().filter(|text| text.contains(word)).count();
        assert_eq!(sent, 1, "the {word} message is projected once: {users:?}");
    }
    assert!(
        users.iter().all(|text| !text.contains("Myrlet Task ID")),
        "the startup prompt is not an Activity item"
    );
    let first = position(&items, "FOLLOWUP-OK");
    let second = position(&items, "RESUMED-OK");
    eprintln!("[evidence] {kind}: FOLLOWUP-OK at {first:?}, RESUMED-OK at {second:?}");
    assert!(
        first.is_some() && second.is_some() && first < second,
        "held follow-up runs before the Resume message"
    );
}
per_harness!(multi_turn);

/// The seq of the first assistant-facing item mentioning `needle`.
pub(crate) fn position(items: &[Value], needle: &str) -> Option<u64> {
    items
        .iter()
        .filter(|item| !super::evidence::is_user(item))
        .find(|item| item["data"].to_string().contains(needle))
        .and_then(|item| item["seq"].as_u64())
}

pub(crate) const TICKS: &str = "Run exactly this shell command with your shell tool and wait for \
     it to finish: for i in $(seq 1 90); do echo tick >> ticks.txt; sleep 1; done ; \
     After it finishes, reply with only the word COUNTED.";

/// Steer during a tool call, Pause during it, observe whether the tool keeps running, Resume.
async fn tool_pause(kind: &'static str) {
    let env = RealEnv::start(kind, 1, "").await;
    let id = env.submit("Tool", TICKS, &["--timeout-seconds", TIMEOUT]);
    env.wait_file_lines(&id, "ticks.txt", 3, LONG);

    let steer = env.control(&[
        "append",
        &id,
        "--steer",
        "--message",
        "When you reply at the end, also include the word STEERED.",
    ]);
    match kind {
        "claude" => assert_eq!(outcome(&steer), ("unsupported", "notSupported")),
        _ => assert_eq!(
            (outcome(&steer).0, steer["delivery"].as_str()),
            ("accepted", Some("steer")),
            "steer: {steer}"
        ),
    }

    let pause = env.control(&["pause", &id]);
    assert_eq!(outcome(&pause).0, "accepted", "pause: {pause}");
    let at_pause = line_count(&env.task_dir(&id).join("ticks.txt"));
    tokio::time::sleep(Duration::from_secs(5)).await;
    let after = line_count(&env.task_dir(&id).join("ticks.txt"));
    let looping = pgrep("seq 1 90");
    eprintln!(
        "[evidence] {kind}: pause during tool call {:?}; ticks {at_pause} -> {after} in 5 s; \
         tool shell processes alive: {looping:?}",
        outcome(&pause)
    );
    if kind == "codex" {
        assert_eq!(outcome(&pause).1, "toolsMayContinue");
    } else {
        assert!(after <= at_pause + 1, "the tool stopped on Pause");
        assert!(looping.is_empty(), "no tool child survives the Pause");
    }
    assert_eq!(env.status(&id), "dispatched");

    let resume = env.control(&[
        "resume",
        &id,
        "--message",
        "Do not run the command again. Reply with only the word RESUMED-OK.",
    ]);
    assert_eq!(outcome(&resume).0, "accepted", "resume: {resume}");
    env.wait_finished(&id, LONG);
    let items = settled_task_evidence(&env, &id).await;
    eprintln!(
        "[evidence] {kind}: RESUMED-OK in timeline: {}; STEERED: {}; tool shell processes \
         after Finish: {:?}",
        timeline_mentions(&items, "RESUMED-OK"),
        timeline_mentions(&items, "STEERED"),
        pgrep("seq 1 90")
    );
    assert!(
        pgrep("seq 1 90").is_empty(),
        "no tool child survives Finish"
    );
}
per_harness!(tool_pause);

/// A follow-up appended during a short turn and another right at its completion: each is
/// either accepted and delivered, or refused; never accepted and lost.
async fn near_completion(kind: &'static str) {
    let env = RealEnv::start(kind, 1, "").await;
    let id = env.submit(
        "Short",
        "Do not use any tools. Reply with only the word FIRST.",
        &["--timeout-seconds", TIMEOUT],
    );
    // The first turn is running (a control during launch is `unavailable`, nothing sent).
    let started = match kind {
        "claude" => "\"subtype\":\"init\"",
        "codex" => "turn/started",
        _ => "\"type\":\"agent_start\"",
    };
    env.wait_marker(&id, started, LONG);
    let during = env.control(&[
        "append",
        &id,
        "--message",
        "Reply with only the word SECOND.",
    ]);
    // Right after the first settlement record reaches stdout.
    let marker = match kind {
        "claude" => "\"type\":\"result\"",
        "codex" => "turn/completed",
        _ => "\"type\":\"turn_end\"",
    };
    env.wait_marker(&id, marker, LONG);
    let at_end = env.control(&[
        "append",
        &id,
        "--message",
        "Reply with only the word THIRD.",
    ]);
    env.wait_finished(&id, LONG);
    let items = settled_task_evidence(&env, &id).await;
    for (reply, word) in [(&during, "SECOND"), (&at_end, "THIRD")] {
        let delivered = timeline_mentions(&items, word);
        eprintln!(
            "[evidence] {kind}: append {word}: {:?} -> delivered {delivered}",
            outcome(reply)
        );
        match outcome(reply).0 {
            "accepted" => assert!(delivered, "accepted {word} was delivered"),
            "rejected" => assert!(
                matches!(outcome(reply).1, "closing" | "taskNotDispatched"),
                "refused only because handling ended: {reply}"
            ),
            "unavailable" => assert!(
                matches!(outcome(reply).1, "noLiveExecution" | "controlChannelLost"),
                "nothing was sent natively: {reply}"
            ),
            other => panic!("unexpected append outcome {other}: {reply}"),
        }
    }
}
per_harness!(near_completion);

/// PIDs whose command line contains `pattern`.
pub(crate) fn pgrep(pattern: &str) -> Vec<String> {
    let output = std::process::Command::new("pgrep")
        .args(["-f", pattern])
        .output()
        .expect("pgrep");
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}
