//! Shared parser-test fixtures: the retained real captures and the small projections every
//! Harness module asserts against.

use std::io::Read;

use execution::{ActivityEvent, ActivityParser, Projected, RunFacts};
use protocol::Usage;
use serde_json::json;

// Fixtures are real captures sanitized for the repository:
//   claude.jsonl  claude 2.1.337  `claude -p --input-format stream-json --output-format
//                                 stream-json --verbose --replay-user-messages` (two turns,
//                                 plus a control_request/control_response interrupt exchange)
//   codex.jsonl   codex-cli 0.172.0  `codex app-server` JSON-RPC (initialize, thread/start,
//                                    two turn/start turns, a real fileChange item)
//   pi.jsonl      pi 1.6.0  `pi --mode rpc` (two prompt turns, a get_state reply)
pub(crate) const CLAUDE: &str = include_str!("../fixtures/activity/claude.jsonl");
pub(crate) const CODEX: &str = include_str!("../fixtures/activity/codex.jsonl");
pub(crate) const PI: &str = include_str!("../fixtures/activity/pi.jsonl");

pub(crate) fn parse(kind: execution::HarnessKind, jsonl: &str) -> (Vec<Projected>, RunFacts) {
    let mut parser = ActivityParser::new(kind);
    let mut projected = Vec::new();
    for line in jsonl.lines() {
        projected.extend(parser.push_line(line));
    }
    projected.extend(parser.finish());
    (projected, parser.facts().clone())
}

pub(crate) fn events(projected: Vec<Projected>) -> Vec<ActivityEvent> {
    projected
        .into_iter()
        .filter_map(|entry| match entry {
            Projected::Item(event) => Some(event),
            Projected::Summary(_) => None,
        })
        .collect()
}

pub(crate) fn summaries(projected: &[Projected]) -> Vec<String> {
    projected
        .iter()
        .filter_map(|entry| match entry {
            Projected::Summary(text) => Some(text.clone()),
            Projected::Item(_) => None,
        })
        .collect()
}

pub(crate) fn usage(
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_read_tokens: Option<u64>,
    cache_write_tokens: Option<u64>,
    reasoning_tokens: Option<u64>,
) -> Usage {
    Usage {
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        reasoning_tokens,
    }
}

/// One JSON record per line, as the Harness writes them.
pub(crate) fn stream(records: &[serde_json::Value]) -> String {
    records
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

/// The final-turn outcome of one streamed kind.
pub(crate) fn outcome(
    kind: execution::HarnessKind,
    records: &[serde_json::Value],
) -> Option<protocol::RunEndOutcome> {
    parse(kind, &stream(records)).1.end_outcome
}

/// A minimal Pi assistant `message_end` with `stopReason` and native failure text.
pub(crate) fn pi_message(stop: &str, error: Option<&str>) -> serde_json::Value {
    let mut message = json!({"role":"assistant","content":[{"type":"text","text":"x"}],"stopReason":stop,"usage":{"input":1,"output":1,"cacheRead":0,"cacheWrite":0}});
    if let Some(error) = error {
        message["errorMessage"] = json!(error);
    }
    json!({"type":"message_end","message":message})
}

/// Compress `path` and decompress it again, asserting the archive preserves the exact bytes.
pub(crate) fn assert_archive_roundtrip(path: &std::path::Path, raw: &str) {
    let archive = execution::compress_events(path).unwrap();
    assert_eq!(archive.raw_length, raw.len() as u64);
    assert_eq!(archive.raw_sha256, protocol::sha256_hex(raw.as_bytes()));
    let mut decompressed = Vec::new();
    flate2::read::GzDecoder::new(archive.compressed.as_slice())
        .read_to_end(&mut decompressed)
        .unwrap();
    assert_eq!(decompressed, raw.as_bytes());
}
