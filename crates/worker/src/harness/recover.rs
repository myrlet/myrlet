//! Rebuild a live driver's native protocol state from the durable Task record and the
//! per-Task shim socket after a Worker restart.

use std::io;
use std::path::Path;

use protocol::CompletionPolicy;

use crate::task_store::LocalRound;

use super::codec::{Codec, RecoveryCodec};
use super::follow::Framer;
use super::state::{Machine, Native, Span};
use super::HarnessKind;

/// What one recovered live execution needs to resume its driver.
pub(crate) struct RecoveredSurface {
    pub codec: Codec,
    pub machine: Machine,
    /// Complete native observations from the durable open-boundary onward, with their exact
    /// `events.jsonl` byte intervals, replayed before live following resumes.
    pub replay: Vec<(Span, Vec<Native>)>,
    /// Byte offset after the last complete record scanned; live following starts here.
    pub follow_offset: u64,
}

/// Scan the existing `events.jsonl`, rebuild the native codec/protocol state, and prepare
/// the state machine for the durable Round boundary.
pub(crate) async fn recover_surface(
    kind: HarnessKind,
    task_dir: &Path,
    events_path: &Path,
    model: Option<&str>,
    completion_policy: CompletionPolicy,
    rounds: &[LocalRound],
    has_execution: bool,
) -> io::Result<RecoveredSurface> {
    use tokio::io::AsyncReadExt;

    let open_round = rounds
        .iter()
        .rev()
        .find(|round| round.ended_at_ms.is_none());
    let replay_from = match open_round {
        Some(round) => Some(round.start_offset.unwrap_or(0)),
        None if rounds.is_empty() => Some(0),
        None => None,
    };
    let next_round = open_round.map_or_else(
        || {
            rounds
                .last()
                .map_or(1, |round| round.number.saturating_add(1))
        },
        |round| round.number.saturating_add(1),
    );
    let turn_active = match open_round {
        Some(_) => true,
        None => rounds.is_empty() && has_execution,
    };

    let mut file = match tokio::fs::File::open(events_path).await {
        Ok(file) => Some(file),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let mut framer = Framer::new(0);
    let mut recovery = RecoveryCodec::new(kind, task_dir, model);
    let mut replay = Vec::new();
    let mut follow_offset = 0;
    let mut capabilities = None;
    let mut active_children = 0;

    if let Some(file) = file.as_mut() {
        let mut chunk = vec![0_u8; 64 * 1024];
        loop {
            let read = file.read(&mut chunk).await?;
            if read == 0 {
                break;
            }
            for record in framer.push(&chunk[..read]) {
                let events = record
                    .bytes
                    .as_deref()
                    .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(bytes).ok())
                    .map(|value| recovery.decode(&value))
                    .unwrap_or_default();
                for event in &events {
                    match event {
                        Native::Capabilities { steer, interrupt } => {
                            capabilities = Some((*steer, *interrupt));
                        }
                        Native::ChildAgentsChanged { active } => active_children = *active,
                        _ => {}
                    }
                }
                follow_offset = record.end;
                if let Some(from) = replay_from {
                    if record.start >= from && !events.is_empty() {
                        replay.push((
                            Span {
                                start: record.start,
                                end: record.end,
                            },
                            events,
                        ));
                    }
                }
            }
        }
    }

    let harness = kind.harness();
    let machine = Machine::resume(
        harness.profile,
        completion_policy,
        has_execution,
        open_round.map(|round| round.number),
        next_round,
        turn_active,
        capabilities,
        active_children,
    );
    Ok(RecoveredSurface {
        codec: recovery.into_codec(),
        machine,
        replay,
        follow_offset,
    })
}
