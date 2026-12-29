//! Opaque, validated continuation state for a budget-bounded attention scan.

use std::collections::{HashMap, HashSet};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use protocol::{
    is_message_id, SpaceId, TaskId, WatchWorkerBaseline, WatchWorkerEvent, WatchWorkerTracker,
    WorkerId,
};
use serde::{Deserialize, Serialize};

use super::source::Scan;
use super::Position;

/// Maximum opaque continuation cursor size accepted or produced by the Hub.
const MAX_CONTINUATION_BYTES: usize = 64 * 1024;
const CONTINUATION_PREFIX: &str = "watch2:";
const CONTINUATION_VERSION: u8 = 2;

/// Opaque resume state for a scan that stopped at its budget.
///
/// Baselines are immutable for unvisited ranges and are advanced only once their range
/// has been covered completely, so resuming cannot skip or replay a message.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ScanContinuation {
    pub(super) version: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) space: Option<SpaceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) inbox_baseline: Option<Position>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) inbox_resume: Option<Position>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) inbox_newest: Option<Position>,
    #[serde(default)]
    pub(super) inbox_finished: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) chat_baselines: Vec<(SpaceId, Position)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) spaces: Vec<SpaceId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) failed_baseline: Vec<TaskId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) pending_failed: Vec<TaskId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) worker_baselines: Vec<(WorkerId, WatchWorkerBaseline)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) pending_workers: Vec<WatchWorkerEvent>,
    #[serde(default)]
    pub(super) index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) before: Option<Position>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) chat_newest: Option<Position>,
}

impl ScanContinuation {
    fn validate(&self) -> Result<(), String> {
        let malformed = || "continuation is not a cursor this Hub issued".to_owned();
        if self.version != CONTINUATION_VERSION {
            return Err(malformed());
        }
        if self
            .space
            .as_ref()
            .is_some_and(|space| !space.is_canonical())
        {
            return Err(malformed());
        }
        let positions = [
            self.inbox_baseline.as_ref(),
            self.inbox_resume.as_ref(),
            self.inbox_newest.as_ref(),
            self.before.as_ref(),
            self.chat_newest.as_ref(),
        ];
        if positions
            .into_iter()
            .flatten()
            .any(|(_, id)| !is_message_id(id))
        {
            return Err(malformed());
        }
        let mut seen_spaces = HashSet::new();
        if self
            .spaces
            .iter()
            .any(|space| !space.is_canonical() || !seen_spaces.insert(space.as_str()))
        {
            return Err(malformed());
        }
        let mut seen_baselines = HashSet::new();
        if self.chat_baselines.iter().any(|(space, (_, id))| {
            !space.is_canonical() || !seen_baselines.insert(space.as_str()) || !is_message_id(id)
        }) {
            return Err(malformed());
        }
        let mut seen_failed = HashSet::new();
        if self
            .failed_baseline
            .iter()
            .any(|task| !seen_failed.insert(task.as_str()))
        {
            return Err(malformed());
        }
        let mut seen_pending_failed = HashSet::new();
        if self
            .pending_failed
            .iter()
            .any(|task| !seen_pending_failed.insert(task.as_str()))
        {
            return Err(malformed());
        }
        let mut seen_workers = HashSet::new();
        if self
            .worker_baselines
            .iter()
            .any(|(worker, _)| !seen_workers.insert(worker.as_str()))
        {
            return Err(malformed());
        }
        if self.index > self.spaces.len() {
            return Err(malformed());
        }
        if self.inbox_finished && self.inbox_resume.is_some() {
            return Err(malformed());
        }
        if self.index == self.spaces.len() && (self.before.is_some() || self.chat_newest.is_some())
        {
            return Err(malformed());
        }
        if self.inbox_finished && self.index == self.spaces.len() {
            return Err(malformed());
        }
        Ok(())
    }
}

fn encode_continuation(continuation: &ScanContinuation) -> Result<String, String> {
    let json = serde_json::to_vec(continuation)
        .map_err(|error| format!("could not encode attention continuation: {error}"))?;
    if json.len() > MAX_CONTINUATION_BYTES {
        return Err("attention continuation exceeds the Hub size bound".to_owned());
    }
    let raw = format!("{CONTINUATION_PREFIX}{}", URL_SAFE_NO_PAD.encode(&json));
    if raw.len() > MAX_CONTINUATION_BYTES {
        return Err("attention continuation exceeds the Hub size bound".to_owned());
    }
    Ok(raw)
}

pub(super) fn decode_continuation(raw: &str) -> Result<ScanContinuation, String> {
    let malformed = || "continuation is not a cursor this Hub issued".to_owned();
    if raw.len() > MAX_CONTINUATION_BYTES {
        return Err("continuation exceeds the Hub size bound".to_owned());
    }
    let encoded = raw
        .strip_prefix(CONTINUATION_PREFIX)
        .ok_or_else(malformed)?;
    let bytes = URL_SAFE_NO_PAD.decode(encoded).map_err(|_| malformed())?;
    if bytes.len() > MAX_CONTINUATION_BYTES {
        return Err("continuation exceeds the Hub size bound".to_owned());
    }
    let continuation: ScanContinuation = serde_json::from_slice(&bytes).map_err(|_| malformed())?;
    continuation.validate()?;
    Ok(continuation)
}

pub(super) fn build_continuation(
    space: Option<&SpaceId>,
    inbox_baseline: Option<&Position>,
    failed_baseline: &HashSet<TaskId>,
    workers: &WatchWorkerTracker,
    chat_baselines: &HashMap<String, Position>,
    scan: &Scan,
) -> Result<String, String> {
    let mut baselines: Vec<(SpaceId, Position)> = chat_baselines
        .iter()
        .map(|(space, position)| (SpaceId::new(space.clone()), position.clone()))
        .collect();
    baselines.sort_by(|left, right| left.0.as_str().cmp(right.0.as_str()));
    let mut failed_baseline: Vec<TaskId> = failed_baseline.iter().cloned().collect();
    failed_baseline.sort();
    let mut worker_baselines: Vec<(WorkerId, WatchWorkerBaseline)> =
        workers.baselines().into_iter().collect();
    worker_baselines.sort_by(|left, right| left.0.cmp(&right.0));
    encode_continuation(&ScanContinuation {
        version: CONTINUATION_VERSION,
        space: space.cloned(),
        inbox_baseline: inbox_baseline.cloned(),
        inbox_resume: scan.inbox_resume.clone(),
        inbox_newest: scan.inbox_newest.clone(),
        inbox_finished: scan.inbox_finished,
        chat_baselines: baselines,
        spaces: scan.spaces.clone(),
        failed_baseline,
        pending_failed: scan.pending_terminals.clone(),
        worker_baselines,
        pending_workers: scan.pending_workers.clone(),
        index: scan.index,
        before: scan.before.clone(),
        chat_newest: scan.chat_newest.clone(),
    })
}
