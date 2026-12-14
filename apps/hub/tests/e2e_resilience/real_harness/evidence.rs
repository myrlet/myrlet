//! Post-run checks shared by the scenarios: the archive is the exact stdout, the Activity
//! timeline has strictly increasing `seq` values with gaps allowed, and Round usage is the sum
//! of the native per-turn values found in `events.jsonl`.

use std::collections::HashSet;
use std::time::Duration;

use serde_json::Value;

use super::RealEnv;

/// Native per-turn usage summed from raw stdout, in the derived Round aggregate's shape.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Totals {
    pub(crate) input: u64,
    pub(crate) output: u64,
    pub(crate) cache_read: u64,
    pub(crate) cache_write: u64,
    pub(crate) turns: u64,
}

/// Sum the attributable per-turn usage records of one Harness's stdout.
pub(crate) fn native_usage(kind: &str, events: &[u8]) -> Totals {
    let mut totals = Totals::default();
    let get = |value: &Value, key: &str| value[key].as_u64().unwrap_or(0);
    // Codex turns this stdout started; `thread/resume` replays an earlier turn's usage.
    let mut codex_turns = HashSet::new();
    for line in events.split(|byte| *byte == b'\n') {
        let Ok(record) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let turn = record["params"]["turn"]["id"]
            .as_str()
            .or(record["result"]["turn"]["id"].as_str());
        if let Some(turn) = turn {
            codex_turns.insert(turn.to_owned());
        }
        match kind {
            "claude" if record["type"] == "result" => {
                let usage = &record["usage"];
                totals.input += get(usage, "input_tokens");
                totals.output += get(usage, "output_tokens");
                totals.cache_read += get(usage, "cache_read_input_tokens");
                totals.cache_write += get(usage, "cache_creation_input_tokens");
                totals.turns += 1;
            }
            "codex"
                if record["method"] == "thread/tokenUsage/updated"
                    && record["params"]["turnId"]
                        .as_str()
                        .is_none_or(|turn| codex_turns.contains(turn)) =>
            {
                let last = &record["params"]["tokenUsage"]["last"];
                let cached = get(last, "cachedInputTokens");
                totals.input += get(last, "inputTokens").saturating_sub(cached);
                totals.output += get(last, "outputTokens");
                totals.cache_read += cached;
                totals.cache_write += get(last, "cacheWriteInputTokens");
                totals.turns += 1;
            }
            "pi" if record["type"] == "message_end" && record["message"]["role"] == "assistant" => {
                let usage = &record["message"]["usage"];
                totals.input += get(usage, "input");
                totals.output += get(usage, "output");
                totals.cache_read += get(usage, "cacheRead");
                totals.cache_write += get(usage, "cacheWrite");
                totals.turns += 1;
            }
            _ => {}
        }
    }
    totals
}

/// The Round aggregate's usage in the same shape (absent values count as zero).
pub(crate) fn run_usage(task: &Value) -> Totals {
    let usage = &task["rounds"]["usage"];
    let get = |key: &str| usage[key].as_u64().unwrap_or(0);
    Totals {
        input: get("inputTokens"),
        output: get("outputTokens"),
        cache_read: get("cacheReadTokens"),
        cache_write: get("cacheWriteTokens"),
        turns: 0,
    }
}

/// Everything a settled Task must satisfy; returns the Activity items for further checks.
pub(crate) async fn settled_task_evidence(env: &RealEnv, id: &str) -> Vec<Value> {
    let local = env.events(id);
    let archive = archive_when_confirmed(env, id).await;
    assert!(
        archive == local,
        "the Hub archive ({} bytes) is the exact local stdout ({} bytes)",
        archive.len(),
        local.len()
    );

    // The final Activity flush precedes Finish, but read again until it stops changing.
    let items = stable_activity(env, id);
    let seqs: Vec<u64> = items
        .iter()
        .filter_map(|item| item["seq"].as_u64())
        .collect();
    assert_eq!(seqs.len(), items.len(), "each item has a sequence");
    assert!(
        seqs.windows(2).all(|pair| pair[0] < pair[1]),
        "Activity is ordered and unique"
    );
    let mut identities = HashSet::new();
    for item in &items {
        if let Some(source) = item["sourceId"].as_str() {
            let identity = (
                item["kind"].as_str().unwrap_or("").to_owned(),
                item["sourceType"].as_str().unwrap_or("").to_owned(),
                source.to_owned(),
            );
            assert!(
                identities.insert(identity.clone()),
                "duplicate Activity item {identity:?}"
            );
        }
    }
    let task = env.task(id);
    assert_eq!(
        task["activityCount"].as_u64(),
        Some(items.len() as u64),
        "activityCount matches the timeline"
    );
    let native = native_usage(env.kind, &local);
    let run = run_usage(&task);
    eprintln!(
        "[evidence] {}: archive {} bytes == events.jsonl; activity {} items (kinds {}); \
         native usage over {} turns {:?}; rounds usage {}",
        env.kind,
        archive.len(),
        items.len(),
        kind_histogram(&items),
        native.turns,
        native,
        task["rounds"]["usage"]
    );
    assert_eq!(
        (run.input, run.output, run.cache_read, run.cache_write),
        (
            native.input,
            native.output,
            native.cache_read,
            native.cache_write
        ),
        "the Round aggregate usage equals the sum of the native per-turn usage"
    );
    // Run facts are retained independently of usage.
    assert!(
        task["run"].get("usage").is_none(),
        "the run record carries no usage: {task}"
    );
    items
}

async fn archive_when_confirmed(env: &RealEnv, id: &str) -> Vec<u8> {
    let deadline = std::time::Instant::now() + Duration::from_secs(90);
    loop {
        if let Some(bytes) = env.archive(id).await {
            return bytes;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the archive of {id} was never confirmed"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

fn stable_activity(env: &RealEnv, id: &str) -> Vec<Value> {
    let mut previous = env.activity(id);
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(500));
        let current = env.activity(id);
        if current == previous {
            return current;
        }
        previous = current;
    }
    previous
}

/// `kind:count` pairs of a timeline, for evidence lines.
pub(crate) fn kind_histogram(items: &[Value]) -> String {
    let mut counts = std::collections::BTreeMap::<String, usize>::new();
    for item in items {
        *counts
            .entry(item["kind"].as_str().unwrap_or("?").to_owned())
            .or_default() += 1;
    }
    counts
        .iter()
        .map(|(kind, count)| format!("{kind}:{count}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// Whether an Activity item is a user message (what the Worker sent, not the Harness).
pub(crate) fn is_user(item: &Value) -> bool {
    item["kind"] == "message" && item["data"]["role"] == "user"
}

/// Text of all `user` message items, in order.
pub(crate) fn user_messages(items: &[Value]) -> Vec<String> {
    items
        .iter()
        .filter(|item| is_user(item))
        .map(|item| item["data"].to_string())
        .collect()
}

/// Whether any Activity item is a `user` message (a request the Worker sent, not the Harness).
pub(crate) fn user_message_items(items: &[Value]) -> Vec<&Value> {
    items.iter().filter(|item| is_user(item)).collect()
}

/// The number of native turns in an Activity timeline, counted as the turn-start boundaries
/// the parsers project for every Harness.
pub(crate) fn turn_starts(items: &[Value]) -> usize {
    items
        .iter()
        .filter(|item| {
            item["kind"] == "lifecycle"
                && item["data"]["scope"] == "turn"
                && item["data"]["phase"] == "start"
        })
        .count()
}

/// Whether any Harness-authored item of the timeline contains `needle`.
pub(crate) fn timeline_mentions(items: &[Value], needle: &str) -> bool {
    items
        .iter()
        .filter(|item| !is_user(item))
        .any(|item| item["data"].to_string().contains(needle))
}
