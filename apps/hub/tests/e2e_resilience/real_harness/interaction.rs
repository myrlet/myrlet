//! Native append interaction against a real Harness: steer and follow-up delivery,
//! request-ID dedupe, and a follow-up appended at turn completion.

use std::time::Duration;

use serde_json::Value;

use super::env::RealEnv;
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

/// An active turn can only accept native follow-ups on Pi.
pub(crate) fn active_follow_up(kind: &str, reply: &Value) -> bool {
    if kind == "pi" {
        outcome(reply).0 == "accepted" && reply["delivery"] == "followUp"
    } else {
        outcome(reply) == ("unsupported", "notSupported")
    }
}

/// Steer and a follow-up while the model streams; duplicate request IDs are answered, and a
/// changed payload under the same ID is refused.
async fn append_steer_and_follow_up(kind: &'static str) {
    let env = RealEnv::start(kind, 1).await;
    let id = env.submit(
        "Generation",
        "Do not use any tools. Write the English words for the numbers one to three hundred, \
         one per line, with no other text.",
        &["--timeout-seconds", TIMEOUT],
    );
    // Streamed assistant output: the turn is active when the append lands.
    let streaming = match kind {
        "pi" => "\"text_delta\"",
        "codex" => "item/agentMessage/delta",
        _ => "\"type\":\"assistant\"",
    };
    env.wait_marker(&id, streaming, LONG);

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

    let follow = env.control(&[
        "append",
        &id,
        "--request-id",
        "a-follow-1",
        "--message",
        "Then reply with only the word FOLLOWUP-OK.",
    ]);
    assert!(active_follow_up(kind, &follow), "follow-up: {follow}");
    let same = env.control(&[
        "append",
        &id,
        "--request-id",
        "a-follow-1",
        "--message",
        "Then reply with only the word FOLLOWUP-OK.",
    ]);
    assert_eq!(outcome(&same), outcome(&follow), "duplicate append: {same}");
    let changed = env.control(&[
        "append",
        &id,
        "--request-id",
        "a-follow-1",
        "--message",
        "a different message",
    ]);
    assert_eq!(outcome(&changed), ("rejected", "requestIdReused"));

    let finished = env.wait_finished(&id, LONG);
    let items = settled_task_evidence(&env, &id).await;
    let users = user_messages(&items);
    eprintln!(
        "[evidence] {kind}: later user messages in Activity: {users:?}; finished {}",
        finished["status"]
    );
    assert!(
        users.iter().all(|text| !text.contains("Myrlet Task ID")),
        "the startup prompt is not an Activity item"
    );
}
per_harness!(append_steer_and_follow_up);

pub(crate) const TICKS: &str = "Run exactly this shell command with your shell tool and wait for \
     it to finish: for i in $(seq 1 90); do echo tick >> ticks.txt; sleep 1; done ; \
     After it finishes, reply with only the word COUNTED.";

/// A follow-up appended during a short turn and another right at its completion: each is
/// either accepted and delivered, or refused; never accepted and lost.
async fn near_completion(kind: &'static str) {
    let env = RealEnv::start(kind, 1).await;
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
            "unsupported" => assert_ne!(kind, "pi"),
            "accepted" => {
                assert!(delivered, "accepted {word} was delivered");
                // An accepted idle input that actually ran is a new Round it started.
                if reply["startsRound"] == true {
                    assert!(
                        reply["roundNumber"].as_u64().is_some_and(|n| n >= 2),
                        "a starting input names the anticipated Round: {reply}"
                    );
                }
            }
            "rejected" => assert!(
                matches!(outcome(reply).1, "closing" | "taskNotLive"),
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
