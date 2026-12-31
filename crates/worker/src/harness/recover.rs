//! Rebuild a live driver's native protocol state from the durable Task record and the
//! per-Task shim socket after a Worker restart.

use std::io;
use std::path::Path;

use protocol::CompletionPolicy;

use crate::task_store::{LifecycleQueue, LocalRound};

use super::codec::{Codec, RecoveryCheckpoint, RecoveryCodec};
use super::follow::Framer;
use super::state::{Machine, Native, Span};
use super::HarnessKind;

/// What one recovered live execution needs to resume its driver.
pub(crate) struct RecoveredSurface {
    pub codec: Option<Codec>,
    pub machine: Machine,
    /// Complete native observations from the durable open-boundary onward, with their exact
    /// `events.jsonl` byte intervals, replayed before live following resumes.
    pub replay: Vec<(Span, Vec<Native>)>,
    /// Byte offset after the last complete record scanned; live following starts here.
    pub follow_offset: u64,
}

/// Scan the existing `events.jsonl`, rebuild the native codec/protocol state, and prepare
/// the state machine for the durable Round boundary.
#[cfg(test)]
pub(crate) async fn recover_surface(
    kind: HarnessKind,
    task_dir: &Path,
    events_path: &Path,
    model: Option<&str>,
    completion_policy: CompletionPolicy,
    rounds: &[LocalRound],
    lifecycle: &LifecycleQueue,
) -> io::Result<RecoveredSurface> {
    recover_surface_with_checkpoint(
        kind,
        task_dir,
        events_path,
        model,
        completion_policy,
        rounds,
        lifecycle,
        None,
    )
    .await
}

/// Recover using the durable boundary checkpoint when present; legacy records without one
/// retain the full byte-zero scan.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn recover_surface_with_checkpoint(
    kind: HarnessKind,
    task_dir: &Path,
    events_path: &Path,
    model: Option<&str>,
    completion_policy: CompletionPolicy,
    rounds: &[LocalRound],
    lifecycle: &LifecycleQueue,
    checkpoint: Option<&RecoveryCheckpoint>,
) -> io::Result<RecoveredSurface> {
    let file = match crate::private_file::open_private_readonly(events_path) {
        Ok(file) => Some(tokio::fs::File::from_std(file)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    recover_surface_reader(
        kind,
        task_dir,
        file,
        model,
        completion_policy,
        rounds,
        lifecycle,
        checkpoint,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn recover_surface_reader<R>(
    kind: HarnessKind,
    task_dir: &Path,
    mut file: Option<R>,
    model: Option<&str>,
    completion_policy: CompletionPolicy,
    rounds: &[LocalRound],
    lifecycle: &LifecycleQueue,
    checkpoint: Option<&RecoveryCheckpoint>,
) -> io::Result<RecoveredSurface>
where
    R: tokio::io::AsyncRead + tokio::io::AsyncSeek + Unpin,
{
    use tokio::io::{AsyncReadExt, AsyncSeekExt};

    let open_round = rounds
        .iter()
        .rev()
        .find(|round| round.ended_at_ms.is_none());
    let mut opening_boundary = match open_round {
        Some(round) => round.start_offset,
        None => rounds.last().map_or(Some(0), |round| round.end_offset),
    };
    let replay_from = opening_boundary.or(open_round.map(|_| 0));
    let next_round = open_round
        .or_else(|| rounds.last())
        .map_or(1, |round| round.number.saturating_add(1));
    // Zero Rounds alone cannot distinguish a prompt awaiting evidence from a
    // definitive rejection. Only the latter is already safe to drain on Close.
    let startup_active = rounds.is_empty() && !lifecycle.startup_rejected;
    let mut next_op = super::codec::recovered_id_base(0) as u64;
    let startup = (matches!(kind, HarnessKind::Acp) && startup_active).then_some(next_op);
    let (mut recovery, scan_from, mut capabilities) = if let Some(checkpoint) = checkpoint {
        if checkpoint.kind() != kind {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "recovery checkpoint Harness kind does not match the Task",
            ));
        }
        let target = opening_boundary.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "recovery checkpoint has no durable Round boundary to anchor it",
            )
        })?;
        if checkpoint.offset() > target {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "recovery checkpoint is ahead of the durable Round boundary",
            ));
        }
        (
            checkpoint.clone().into_recovery(),
            checkpoint.offset(),
            checkpoint.capabilities(),
        )
    } else {
        (RecoveryCodec::new(kind, task_dir, model, startup), 0, None)
    };
    let mut framer = Framer::new(scan_from);
    let mut replay = Vec::new();
    let mut follow_offset = if file.is_some() { scan_from } else { 0 };

    if let Some(file) = file.as_mut() {
        file.seek(std::io::SeekFrom::Start(scan_from)).await?;
        let mut chunk = vec![0_u8; 64 * 1024];
        loop {
            let read = file.read(&mut chunk).await?;
            if read == 0 {
                break;
            }
            for record in framer.push(&chunk[..read]) {
                if opening_boundary == Some(record.start) {
                    recovery.begin_round(open_round.is_some());
                    opening_boundary = None;
                }
                let in_tail = replay_from.is_some_and(|from| record.start >= from);
                let events = record
                    .bytes
                    .as_deref()
                    .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(bytes).ok())
                    .map(|value| {
                        if in_tail {
                            recovery.decode_tail(&value, &mut next_op)
                        } else {
                            recovery.decode(&value)
                        }
                    })
                    .unwrap_or_default();
                for event in &events {
                    if let Native::Capabilities { steer, interrupt } = event {
                        capabilities = Some((*steer, *interrupt));
                    }
                }
                follow_offset = record.end;
                if in_tail && !events.is_empty() {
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

    // A Round can open from an idle Append before the Harness writes its first
    // native record. Reset at the boundary even when replay found no record at it,
    // so the previous Round's child bookkeeping cannot survive into the new Round.
    if opening_boundary.is_some() {
        recovery.begin_round(open_round.is_some());
    }

    let turn_active = open_round.is_some() || startup_active;

    let harness = kind.harness();
    let mut machine = Machine::resume(
        harness.profile,
        completion_policy,
        lifecycle,
        open_round.map(|round| round.number),
        next_round,
        turn_active,
        capabilities,
        next_op,
    );
    let codec = recovery.into_codec();
    if startup_active && codec.is_some() && matches!(kind, HarnessKind::Acp | HarnessKind::Claude) {
        machine.resume_startup();
    }
    if !turn_active {
        if let Some(request_id) = lifecycle.pending_round_start(next_round) {
            machine.resume_idle_request(request_id.to_owned());
        }
    }
    Ok(RecoveredSurface {
        codec,
        machine,
        replay,
        follow_offset,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::state::{Action, Timer};
    use crate::LocalTaskRecord;
    use protocol::{ExecutorKind, LifecycleEvent, RoundEndReason, SlotId, TaskId};
    use std::io::{Cursor, SeekFrom};
    use std::pin::Pin;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::task::{Context, Poll};
    use tokio::io::{AsyncRead, AsyncSeek, ReadBuf};

    fn write_events(path: &Path, bytes: impl AsRef<[u8]>) {
        protocol::write_private_file_atomic(path, bytes.as_ref()).unwrap();
    }

    fn private_tempdir() -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        directory
    }

    struct CountingReader<R> {
        inner: R,
        bytes_read: Arc<AtomicUsize>,
    }

    impl<R> CountingReader<R> {
        fn new(inner: R) -> (Self, Arc<AtomicUsize>) {
            let bytes_read = Arc::new(AtomicUsize::new(0));
            (
                Self {
                    inner,
                    bytes_read: Arc::clone(&bytes_read),
                },
                bytes_read,
            )
        }
    }

    impl<R: AsyncRead + Unpin> AsyncRead for CountingReader<R> {
        fn poll_read(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            let before = buf.filled().len();
            let this = self.get_mut();
            let result = Pin::new(&mut this.inner).poll_read(cx, buf);
            if matches!(result, Poll::Ready(Ok(()))) {
                this.bytes_read
                    .fetch_add(buf.filled().len() - before, Ordering::Relaxed);
            }
            result
        }
    }

    impl<R: AsyncSeek + Unpin> AsyncSeek for CountingReader<R> {
        fn start_seek(self: Pin<&mut Self>, position: SeekFrom) -> io::Result<()> {
            Pin::new(&mut self.get_mut().inner).start_seek(position)
        }

        fn poll_complete(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<u64>> {
            Pin::new(&mut self.get_mut().inner).poll_complete(cx)
        }
    }

    #[tokio::test]
    async fn recovered_claude_queue_spans_replay_and_live_consumption() {
        use serde_json::json;
        let dir = private_tempdir();
        let kind = HarnessKind::Claude;
        let checkpoint = RecoveryCheckpoint::capture(0, None, &(kind.harness().codec)());
        let mut round = LocalRound::new(1, 1);
        round.start_offset = Some(0);
        let path = dir.path().join("events.jsonl");
        let queued = json!({"type":"command_lifecycle","state":"queued","command_uuid":"q"});
        let result = json!({"type":"result","result":"first"});
        write_events(
            &path,
            [queued, result]
                .iter()
                .flat_map(super::super::codec::line)
                .collect::<Vec<_>>(),
        );
        let surface = recover_surface_with_checkpoint(
            kind,
            dir.path(),
            &path,
            None,
            CompletionPolicy::Manual,
            &[round],
            &LifecycleQueue::default(),
            Some(&checkpoint),
        )
        .await
        .unwrap();
        let mut machine = surface.machine;
        for (_, events) in surface.replay {
            for event in events {
                machine.native(event);
            }
        }
        assert_eq!(machine.open_round(), Some(1));
        let mut live = surface.codec.unwrap();
        for record in [
            json!({"type":"command_lifecycle","state":"started","command_uuid":"q"}),
            json!({"type":"system","subtype":"init"}),
            json!({"type":"result","result":"second"}),
        ] {
            for event in live.decode_value(&record).events {
                machine.native(event);
            }
        }
        assert_eq!(machine.open_round(), None);
    }

    #[tokio::test]
    async fn checkpoint_recovery_reads_only_open_round_tail_and_matches_legacy_scan() {
        use serde_json::json;

        let dir = private_tempdir();
        let kind = HarnessKind::Claude;
        let closed_record = json!({"type": "assistant"});
        let mut prefix = Vec::new();
        for _ in 0..10_000 {
            prefix.extend(super::super::codec::line(&closed_record));
        }
        let history_child = json!({
            "type": "system",
            "subtype": "background_tasks_changed",
            "tasks": [{"task_type": "local_agent", "task_id": "agent-1"}],
        });
        prefix.extend(super::super::codec::line(&history_child));
        let boundary = prefix.len() as u64;

        let mut live_codec = (kind.harness().codec)();
        live_codec.decode_value(&history_child);
        let checkpoint = RecoveryCheckpoint::capture(boundary, None, &live_codec);

        let tail = [
            json!({"type": "assistant"}),
            json!({
                "type": "system",
                "subtype": "background_tasks_changed",
                "tasks": [
                    {"task_type": "local_agent", "task_id": "agent-1"},
                    {"task_type": "local_agent", "task_id": "agent-2"},
                ],
            }),
        ]
        .iter()
        .flat_map(super::super::codec::line)
        .collect::<Vec<_>>();
        let tail_len = tail.len();
        let mut events = prefix;
        events.extend(&tail);

        let mut first = LocalRound::new(1, 1);
        first.ended_at_ms = Some(2);
        first.start_offset = Some(0);
        first.end_offset = Some(boundary);
        let mut second = LocalRound::new(2, 3);
        second.start_offset = Some(boundary);
        let rounds = [first, second];
        let lifecycle = LifecycleQueue::default();

        let (reader, fast_read) = CountingReader::new(Cursor::new(events.clone()));
        let fast = recover_surface_reader(
            kind,
            dir.path(),
            Some(reader),
            None,
            CompletionPolicy::Manual,
            &rounds,
            &lifecycle,
            Some(&checkpoint),
        )
        .await
        .unwrap();
        assert_eq!(
            fast_read.load(Ordering::Relaxed),
            tail_len,
            "checkpoint recovery must read only the open-Round tail"
        );

        let (reader, legacy_read) = CountingReader::new(Cursor::new(events.clone()));
        let oracle = recover_surface_reader(
            kind,
            dir.path(),
            Some(reader),
            None,
            CompletionPolicy::Manual,
            &rounds,
            &lifecycle,
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            legacy_read.load(Ordering::Relaxed),
            events.len(),
            "the legacy oracle scans from byte zero"
        );
        assert!(events.len() > 100_000);

        assert_eq!(fast.follow_offset, oracle.follow_offset);
        assert_eq!(fast.replay, oracle.replay);
        assert_eq!(fast.machine.open_round(), oracle.machine.open_round());
        assert_eq!(
            fast.machine.control_available(),
            oracle.machine.control_available()
        );

        let probe = json!({
            "type": "system",
            "subtype": "background_tasks_changed",
            "tasks": [{"task_type": "local_agent", "task_id": "agent-1"}],
        });
        let mut fast_codec = fast
            .codec
            .expect("checkpoint restores Claude Session state");
        let mut oracle_codec = oracle
            .codec
            .expect("legacy scan restores Claude Session state");
        assert_eq!(
            fast_codec.decode_value(&probe).events,
            oracle_codec.decode_value(&probe).events
        );
    }

    #[tokio::test]
    async fn pi_checkpoint_recovery_reads_only_open_round_tail_and_matches_legacy_scan() {
        use serde_json::json;

        let dir = private_tempdir();
        let kind = HarnessKind::Pi;
        let closed_record = json!({"type": "message_end", "message": {
            "role": "assistant",
            "content": [{"type": "text", "text": "closed round"}],
        }});
        let mut prefix = Vec::new();
        for _ in 0..5_000 {
            prefix.extend(super::super::codec::line(&closed_record));
        }
        let boundary = prefix.len() as u64;
        let live = (kind.harness().codec)();
        let checkpoint = RecoveryCheckpoint::capture(boundary, None, &live);

        let tail = [
            json!({"type": "message_end", "message": {
                "role": "assistant",
                "content": [{"type": "text", "text": "open round"}],
            }}),
            json!({"type": "agent_settled", "aborted": false}),
        ]
        .iter()
        .flat_map(super::super::codec::line)
        .collect::<Vec<_>>();
        let tail_len = tail.len();
        let mut events = prefix;
        events.extend(&tail);

        let mut first = LocalRound::new(1, 1);
        first.ended_at_ms = Some(2);
        first.start_offset = Some(0);
        first.end_offset = Some(boundary);
        let mut second = LocalRound::new(2, 3);
        second.start_offset = Some(boundary);
        let rounds = [first, second];
        let lifecycle = LifecycleQueue::default();

        let (reader, fast_read) = CountingReader::new(Cursor::new(events.clone()));
        let fast = recover_surface_reader(
            kind,
            dir.path(),
            Some(reader),
            None,
            CompletionPolicy::Manual,
            &rounds,
            &lifecycle,
            Some(&checkpoint),
        )
        .await
        .unwrap();
        assert_eq!(
            fast_read.load(Ordering::Relaxed),
            tail_len,
            "Pi checkpoint recovery must read only the open-Round tail"
        );

        let (reader, legacy_read) = CountingReader::new(Cursor::new(events.clone()));
        let oracle = recover_surface_reader(
            kind,
            dir.path(),
            Some(reader),
            None,
            CompletionPolicy::Manual,
            &rounds,
            &lifecycle,
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            legacy_read.load(Ordering::Relaxed),
            events.len(),
            "the legacy oracle scans from byte zero"
        );
        assert!(events.len() > 100_000);
        assert_eq!(fast.follow_offset, oracle.follow_offset);
        assert_eq!(fast.replay, oracle.replay);
        assert_eq!(fast.machine.open_round(), oracle.machine.open_round());
        assert_eq!(
            fast.machine.control_available(),
            oracle.machine.control_available()
        );
        assert!(fast.codec.is_some());
        assert!(oracle.codec.is_some());
    }

    #[tokio::test]
    async fn checkpoint_recovery_rejects_mismatched_or_unbounded_checkpoints() {
        let dir = private_tempdir();
        let path = dir.path().join("events.jsonl");
        write_events(&path, b"");
        let checkpoint =
            RecoveryCheckpoint::capture(10, None, &(HarnessKind::Pi.harness().codec)());

        let mut open = LocalRound::new(1, 1);
        open.start_offset = Some(5);
        let wrong_kind = match recover_surface_with_checkpoint(
            HarnessKind::Claude,
            dir.path(),
            &path,
            None,
            CompletionPolicy::Manual,
            &[open.clone()],
            &LifecycleQueue::default(),
            Some(&checkpoint),
        )
        .await
        {
            Ok(_) => panic!("a checkpoint from another Harness kind must be rejected"),
            Err(error) => error,
        };
        assert_eq!(wrong_kind.kind(), io::ErrorKind::InvalidData);
        assert!(wrong_kind.to_string().contains("Harness kind"));

        let ahead = match recover_surface_with_checkpoint(
            HarnessKind::Pi,
            dir.path(),
            &path,
            None,
            CompletionPolicy::Manual,
            &[open],
            &LifecycleQueue::default(),
            Some(&checkpoint),
        )
        .await
        {
            Ok(_) => panic!("a checkpoint ahead of the open Round boundary must be rejected"),
            Err(error) => error,
        };
        assert_eq!(ahead.kind(), io::ErrorKind::InvalidData);
        assert!(ahead
            .to_string()
            .contains("ahead of the durable Round boundary"));

        let mut settled = LocalRound::new(1, 1);
        settled.start_offset = Some(0);
        settled.ended_at_ms = Some(2);
        let unbounded = match recover_surface_with_checkpoint(
            HarnessKind::Pi,
            dir.path(),
            &path,
            None,
            CompletionPolicy::Manual,
            &[settled],
            &LifecycleQueue::default(),
            Some(&checkpoint),
        )
        .await
        {
            Ok(_) => panic!("a checkpoint without a durable Round boundary must be rejected"),
            Err(error) => error,
        };
        assert_eq!(unbounded.kind(), io::ErrorKind::InvalidData);
        assert!(unbounded.to_string().contains("no durable Round boundary"));
    }

    #[tokio::test]
    async fn codex_checkpoint_resumes_the_previous_round_protocol_state() {
        use crate::harness::codex::codec::Codec as CodexCodec;
        use crate::harness::state::Command;
        use serde_json::json;

        let dir = private_tempdir();
        let kind = HarnessKind::Codex;
        let (init_id, _) = {
            let mut live = (kind.harness().codec)();
            live.request("initialize", CodexCodec::initialize_params())
                .unwrap()
        };
        assert_eq!(init_id, 1);

        let mut live = (kind.harness().codec)();
        live.request("initialize", CodexCodec::initialize_params())
            .unwrap();
        let (method, params) = CodexCodec::open_params(dir.path(), None);
        let (thread_id, _) = live.request(method, params).unwrap();
        assert_eq!(thread_id, 2);

        let init_response = json!({"id": 1, "result": {}});
        let thread_response = json!({"id": 2, "result": {"thread": {"id": "t"}}});
        assert_eq!(live.decode_value(&init_response).rpc.len(), 1);
        assert_eq!(live.decode_value(&thread_response).rpc.len(), 1);
        let Codec::Codex(codec) = &mut live else {
            panic!("Codex codec")
        };
        assert_eq!(codec.opened(&thread_response["result"]), Some("t"));

        let prompt_one = live.encode(1, &Command::Prompt("one".into())).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&prompt_one.bytes).unwrap()["id"],
            3
        );
        let turn_one = json!({"id": 3, "result": {"turn": {"id": "one"}}});
        assert!(live
            .decode_value(&turn_one)
            .events
            .contains(&Native::TurnStarted));
        let harness_done = super::super::codec::line(&json!({
            "method": "turn/completed",
            "params": {"threadId": "t", "turn": {"id": "one", "status": "completed"}},
        }));
        assert!(live
            .decode_value(
                &serde_json::from_slice(&harness_done).expect("the turn completion is valid JSON")
            )
            .events
            .contains(&Native::Settled { interrupted: false }));

        let mut prefix = Vec::new();
        prefix.extend(super::super::codec::line(&init_response));
        prefix.extend(super::super::codec::line(&thread_response));
        prefix.extend(super::super::codec::line(&turn_one));
        let unrelated = json!({"method": "server/status", "params": {}});
        for _ in 0..10_000 {
            prefix.extend(super::super::codec::line(&unrelated));
        }
        prefix.extend(harness_done);
        let boundary = prefix.len() as u64;

        let prompt_two = live.encode(2, &Command::Prompt("two".into())).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&prompt_two.bytes).unwrap()["id"],
            4
        );
        let checkpoint = RecoveryCheckpoint::capture(boundary, None, &live);

        let turn_two = json!({"id": 4, "result": {"turn": {"id": "two"}}});
        let harness_done_two = json!({
            "method": "turn/completed",
            "params": {"threadId": "t", "turn": {"id": "two", "status": "completed"}},
        });
        let tail = super::super::codec::line(&turn_two)
            .into_iter()
            .chain(super::super::codec::line(&harness_done_two))
            .collect::<Vec<_>>();
        let tail_len = tail.len();
        prefix.extend(tail);
        let events = prefix;

        let mut first = LocalRound::new(1, 1);
        first.ended_at_ms = Some(2);
        first.start_offset = Some(0);
        first.end_offset = Some(boundary);
        let mut second = LocalRound::new(2, 3);
        second.start_offset = Some(boundary);
        let rounds = [first, second];

        let (reader, fast_read) = CountingReader::new(Cursor::new(events.clone()));
        let fast = recover_surface_reader(
            kind,
            dir.path(),
            Some(reader),
            None,
            CompletionPolicy::Manual,
            &rounds,
            &LifecycleQueue::default(),
            Some(&checkpoint),
        )
        .await
        .unwrap();
        assert_eq!(fast_read.load(Ordering::Relaxed), tail_len);

        let oracle = recover_surface_reader(
            kind,
            dir.path(),
            Some(Cursor::new(events)),
            None,
            CompletionPolicy::Manual,
            &rounds,
            &LifecycleQueue::default(),
            None,
        )
        .await
        .unwrap();
        assert_eq!(fast.follow_offset, oracle.follow_offset);
        assert_eq!(fast.replay, oracle.replay);
        assert_eq!(fast.machine.open_round(), oracle.machine.open_round());

        let probe = json!({
            "method": "turn/started",
            "params": {"threadId": "t", "turn": {"id": "probe"}},
        });
        let mut fast_codec = fast.codec.expect("checkpoint restores Codex state");
        let mut oracle_codec = oracle.codec.expect("legacy scan restores Codex state");
        assert_eq!(
            fast_codec.decode_value(&probe).events,
            oracle_codec.decode_value(&probe).events
        );
    }

    #[tokio::test]
    async fn interrupted_control_stays_uncertain_after_recovery() {
        use protocol::{ControlOperation, ControlOutcome, ControlReason, TaskControlPayload};

        let dir = private_tempdir();
        let mut request = TaskControlPayload {
            task_id: TaskId::new("4QWFZ2T2MR7907R3").unwrap(),
            request_id: "delivery".into(),
            operation: ControlOperation::Append,
            message: Some("private instruction".into()),
            after_round: None,
        };
        let mut lifecycle = LifecycleQueue::default();
        assert!(lifecycle.recent.reserve(&request, None, 1).is_none());
        let checkpoint = serde_json::to_string(&lifecycle).unwrap();
        assert!(!checkpoint.contains("private instruction"));
        let restored = serde_json::from_str(&checkpoint).unwrap();
        let mut machine = recover_surface(
            HarnessKind::Pi,
            dir.path(),
            &dir.path().join("events.jsonl"),
            None,
            CompletionPolicy::Manual,
            &[],
            &restored,
        )
        .await
        .unwrap()
        .machine;

        let retry = machine.control(1, &request);
        assert!(matches!(retry.as_slice(), [Action::Reply {answer, ..}]
            if answer.outcome == ControlOutcome::Uncertain
                && answer.reason == Some(ControlReason::RequestInFlight)));
        request.after_round = Some(1);
        let changed = machine.control(2, &request);
        assert!(matches!(changed.as_slice(), [Action::Reply {answer, ..}]
            if answer.reason == Some(ControlReason::RequestIdReused)));
    }

    #[tokio::test]
    async fn acp_startup_follows_the_first_update_after_replay_without_resending() {
        use serde_json::json;
        let dir = private_tempdir();
        let path = dir.path().join("events.jsonl");
        let records = [
            json!({"id":1,"result":{"protocolVersion":1}}),
            json!({"id":2,"result":{"sessionId":"s"}}),
            json!({"id":3,"result":{}}),
        ];
        write_events(
            &path,
            records
                .iter()
                .flat_map(super::super::codec::line)
                .collect::<Vec<_>>(),
        );
        let update = |session, kind| {
            json!({"method":"session/update", "params":{
            "sessionId":session, "update":{"sessionUpdate":kind}}})
        };
        for rejected in [false, true] {
            let mut queue = LifecycleQueue::default();
            if rejected {
                queue.enqueue(LifecycleEvent::Rejected { request_id: None }, 1);
            }
            let surface = recover_surface(
                HarnessKind::Acp,
                dir.path(),
                &path,
                Some("m"),
                CompletionPolicy::Manual,
                &[],
                &queue,
            )
            .await
            .unwrap();
            assert!(surface.replay.is_empty());
            let mut live = surface.codec.unwrap();
            let mut machine = surface.machine;
            let actions = machine.resume_drain();
            assert!(live
                .decode_value(&update("other", "tool_call"))
                .events
                .is_empty());
            assert!(live.decode_value(&update("s", "plan")).events.is_empty());
            let first = live.decode_value(&update("s", "tool_call"));
            if rejected {
                assert!(actions.is_empty() && first.events.is_empty());
                continue;
            }
            let [Action::Arm {
                timer: timer @ Timer::Reconcile(_),
                ..
            }] = actions.as_slice()
            else {
                panic!("expected only a reconciliation timer: {actions:?}");
            };
            assert_eq!(first.events, [Native::TurnStarted]);
            assert!(matches!(
                machine.native(Native::TurnStarted).as_slice(),
                [Action::Lifecycle {
                    event: LifecycleEvent::Begin {
                        round_number: 1,
                        request_id: None
                    },
                    ..
                }]
            ));
            assert!(machine.timer(*timer).is_empty());
            let terminal = json!({"id":4,"result":{"stopReason":"end_turn"}});
            assert!(live
                .decode_value(&json!({"id":99,"result":{"stopReason":"end_turn"}}))
                .events
                .is_empty());
            let finished = live.decode_value(&terminal);
            let actions: Vec<_> = finished
                .events
                .into_iter()
                .flat_map(|event| machine.native(event))
                .collect();
            assert!(matches!(
                actions.as_slice(),
                [Action::Lifecycle {
                    event: LifecycleEvent::Settle {
                        round_number: 1,
                        reason: RoundEndReason::Idle
                    },
                    ..
                }]
            ));
            assert!(live.decode_value(&terminal).events.is_empty());
        }
    }

    #[tokio::test]
    async fn recovery_replays_a_new_turn_after_the_last_durable_idle() {
        use serde_json::json;

        for completed in [false, true] {
            let dir = private_tempdir();
            let path = dir.path().join("events.jsonl");
            let first = [
                json!({"type": "system", "subtype": "init"}),
                json!({"type": "assistant", "message": {"content": [
                    {"type": "text", "text": "first turn"}
                ]}}),
                json!({"type": "result", "subtype": "success", "is_error": false, "result": "one"}),
            ];
            let mut bytes: Vec<u8> = first.iter().flat_map(super::super::codec::line).collect();
            let boundary = bytes.len() as u64;
            let mut round = LocalRound::new(1, 1);
            round.start_offset = Some(0);
            round.ended_at_ms = Some(2);
            round.end_offset = Some(boundary);

            let mut second = vec![
                json!({"type": "system", "subtype": "init"}),
                json!({"type": "assistant", "message": {"content": [
                    {"type": "text", "text": "second turn"}
                ]}}),
            ];
            if completed {
                second.push(
                    json!({"type": "result", "subtype": "success", "is_error": false, "result": "two"}),
                );
            }
            bytes.extend(second.iter().flat_map(super::super::codec::line));
            write_events(&path, &bytes);

            let mut queue = LifecycleQueue::default();
            let request = protocol::TaskControlPayload {
                task_id: TaskId::new("4QWFZ2T2MR7907R3").unwrap(),
                request_id: "resume-round-two".into(),
                operation: protocol::ControlOperation::Append,
                message: Some("continue".into()),
                after_round: Some(1),
            };
            assert!(queue.recent.reserve(&request, None, 2).is_none());
            queue.recent.record(
                &request.request_id,
                protocol::ControlAnswer {
                    outcome: protocol::ControlOutcome::Accepted,
                    reason: None,
                    round_number: Some(2),
                    starts_round: true,
                },
            );

            let surface = recover_surface(
                HarnessKind::Claude,
                dir.path(),
                &path,
                None,
                CompletionPolicy::Manual,
                &[round.clone()],
                &queue,
            )
            .await
            .unwrap();
            assert_eq!(surface.follow_offset, bytes.len() as u64);
            assert!(!surface.replay.is_empty());
            assert!(surface
                .replay
                .iter()
                .all(|(span, _)| span.start >= boundary));

            let mut machine = surface.machine;
            let mut lifecycle = Vec::new();
            for (span, events) in surface.replay {
                machine.observe(span);
                for event in events {
                    lifecycle.extend(machine.native(event).into_iter().filter_map(|action| {
                        if let Action::Lifecycle { event, .. } = action {
                            Some(event)
                        } else {
                            None
                        }
                    }));
                }
            }

            let expected = if completed {
                vec![
                    LifecycleEvent::Begin {
                        round_number: 2,
                        request_id: Some("resume-round-two".into()),
                    },
                    LifecycleEvent::Settle {
                        round_number: 2,
                        reason: RoundEndReason::Idle,
                    },
                ]
            } else {
                vec![LifecycleEvent::Begin {
                    round_number: 2,
                    request_id: Some("resume-round-two".into()),
                }]
            };
            assert_eq!(lifecycle, expected, "completed={completed}");
            assert_eq!(machine.open_round(), (!completed).then_some(2));
            assert!(machine.control_available());

            let mut open_round = LocalRound::new(2, 3);
            open_round.start_offset = Some(boundary);
            open_round.request_id = Some("resume-round-two".into());
            let mut consumed = queue.clone();
            consumed.consume_round_start("resume-round-two");
            let surface = recover_surface(
                HarnessKind::Claude,
                dir.path(),
                &path,
                None,
                CompletionPolicy::Manual,
                &[round, open_round],
                &consumed,
            )
            .await
            .unwrap();
            let mut machine = surface.machine;
            let mut lifecycle = Vec::new();
            for (span, events) in surface.replay {
                machine.observe(span);
                for event in events {
                    lifecycle.extend(machine.native(event).into_iter().filter_map(|action| {
                        if let Action::Lifecycle { event, .. } = action {
                            Some(event)
                        } else {
                            None
                        }
                    }));
                }
            }
            let expected = if completed {
                vec![LifecycleEvent::Settle {
                    round_number: 2,
                    reason: RoundEndReason::Idle,
                }]
            } else {
                Vec::new()
            };
            assert_eq!(
                lifecycle, expected,
                "duplicate recovery completed={completed}"
            );
            assert_eq!(machine.open_round(), (!completed).then_some(2));
        }
    }

    #[tokio::test]
    async fn checkpoint_recovery_replays_a_pi_turn_after_the_last_durable_idle() {
        use serde_json::json;

        for completed in [false, true] {
            let dir = private_tempdir();
            let path = dir.path().join("events.jsonl");
            let first = [
                json!({
                    "id": "myrlet-1",
                    "type": "response",
                    "command": "prompt",
                    "success": true,
                    "data": {}
                }),
                json!({"type": "agent_start"}),
                json!({"type": "agent_settled", "aborted": false}),
            ];
            let mut bytes: Vec<u8> = first.iter().flat_map(super::super::codec::line).collect();
            let boundary = bytes.len() as u64;

            let mut codec = (HarnessKind::Pi.harness().codec)();
            for record in &first {
                codec.decode_value(record);
            }
            codec.round_settled();
            let checkpoint = RecoveryCheckpoint::capture(boundary, None, &codec);

            let mut round = LocalRound::new(1, 1);
            round.start_offset = Some(0);
            round.ended_at_ms = Some(2);
            round.end_offset = Some(boundary);

            let mut second = vec![json!({"type": "agent_start"})];
            if completed {
                second.push(json!({"type": "agent_settled", "aborted": false}));
            }
            bytes.extend(second.iter().flat_map(super::super::codec::line));
            write_events(&path, &bytes);

            let mut queue = LifecycleQueue::default();
            let request = protocol::TaskControlPayload {
                task_id: TaskId::new("4QWFZ2T2MR7907R3").unwrap(),
                request_id: "resume-pi-round-two".into(),
                operation: protocol::ControlOperation::Append,
                message: Some("continue".into()),
                after_round: Some(1),
            };
            assert!(queue.recent.reserve(&request, None, 2).is_none());
            queue.recent.record(
                &request.request_id,
                protocol::ControlAnswer {
                    outcome: protocol::ControlOutcome::Accepted,
                    reason: None,
                    round_number: Some(2),
                    starts_round: true,
                },
            );

            let surface = recover_surface_with_checkpoint(
                HarnessKind::Pi,
                dir.path(),
                &path,
                None,
                CompletionPolicy::Manual,
                &[round],
                &queue,
                Some(&checkpoint),
            )
            .await
            .unwrap();
            assert_eq!(surface.follow_offset, bytes.len() as u64);
            assert!(!surface.replay.is_empty());
            assert!(surface
                .replay
                .iter()
                .all(|(span, _)| span.start >= boundary));

            let mut machine = surface.machine;
            let mut lifecycle = Vec::new();
            for (span, events) in surface.replay {
                machine.observe(span);
                for event in events {
                    lifecycle.extend(machine.native(event).into_iter().filter_map(|action| {
                        if let Action::Lifecycle { event, .. } = action {
                            Some(event)
                        } else {
                            None
                        }
                    }));
                }
            }
            let expected = if completed {
                vec![
                    LifecycleEvent::Begin {
                        round_number: 2,
                        request_id: Some("resume-pi-round-two".into()),
                    },
                    LifecycleEvent::Settle {
                        round_number: 2,
                        reason: RoundEndReason::Idle,
                    },
                ]
            } else {
                vec![LifecycleEvent::Begin {
                    round_number: 2,
                    request_id: Some("resume-pi-round-two".into()),
                }]
            };
            assert_eq!(lifecycle, expected, "completed={completed}");
            assert_eq!(machine.open_round(), (!completed).then_some(2));
            assert!(machine.control_available());
        }
    }

    #[tokio::test]
    async fn recovery_keeps_an_unchanged_idle_execution_idle() {
        use serde_json::json;

        let dir = private_tempdir();
        let path = dir.path().join("events.jsonl");
        let first = [
            json!({"type": "system", "subtype": "init"}),
            json!({"type": "result", "subtype": "success", "is_error": false, "result": "one"}),
        ];
        let bytes: Vec<u8> = first.iter().flat_map(super::super::codec::line).collect();
        write_events(&path, &bytes);
        let mut round = LocalRound::new(1, 1);
        round.start_offset = Some(0);
        round.ended_at_ms = Some(2);
        round.end_offset = Some(bytes.len() as u64);

        let surface = recover_surface(
            HarnessKind::Claude,
            dir.path(),
            &path,
            None,
            CompletionPolicy::Manual,
            &[round],
            &LifecycleQueue::default(),
        )
        .await
        .unwrap();

        assert!(surface.replay.is_empty());
        assert!(surface.machine.control_available());
        assert_eq!(surface.machine.open_round(), None);
    }

    #[tokio::test]
    async fn recovery_replays_round_one_after_a_zero_round_idle() {
        use serde_json::json;

        for completed in [false, true] {
            let dir = private_tempdir();
            let path = dir.path().join("events.jsonl");
            let mut bytes = super::super::codec::line(&json!({
                "id": "myrlet-1",
                "type": "response",
                "command": "prompt",
                "success": false,
                "error": "rejected"
            }));
            bytes.extend(super::super::codec::line(&json!({"type": "agent_start"})));
            if completed {
                bytes.extend(super::super::codec::line(
                    &json!({"type": "agent_settled", "aborted": false}),
                ));
            }
            write_events(&path, &bytes);

            let mut queue = LifecycleQueue::default();
            queue.enqueue(LifecycleEvent::Rejected { request_id: None }, 1);
            let request = protocol::TaskControlPayload {
                task_id: TaskId::new("4QWFZ2T2MR7907R3").unwrap(),
                request_id: "idle-round-one".into(),
                operation: protocol::ControlOperation::Append,
                message: Some("continue".into()),
                after_round: None,
            };
            assert!(queue.recent.reserve(&request, None, 1).is_none());
            queue.recent.record(
                &request.request_id,
                protocol::ControlAnswer {
                    outcome: protocol::ControlOutcome::Accepted,
                    reason: None,
                    round_number: Some(1),
                    starts_round: true,
                },
            );

            let surface = recover_surface(
                HarnessKind::Pi,
                dir.path(),
                &path,
                None,
                CompletionPolicy::Manual,
                &[],
                &queue,
            )
            .await
            .unwrap();
            assert_eq!(surface.follow_offset, bytes.len() as u64);
            assert!(!surface.replay.is_empty());

            let mut machine = surface.machine;
            let mut lifecycle = Vec::new();
            for (span, events) in surface.replay {
                machine.observe(span);
                for event in events {
                    lifecycle.extend(machine.native(event).into_iter().filter_map(|action| {
                        if let Action::Lifecycle { event, .. } = action {
                            Some(event)
                        } else {
                            None
                        }
                    }));
                }
            }

            let expected = if completed {
                vec![
                    LifecycleEvent::Begin {
                        round_number: 1,
                        request_id: Some("idle-round-one".into()),
                    },
                    LifecycleEvent::Settle {
                        round_number: 1,
                        reason: RoundEndReason::Idle,
                    },
                ]
            } else {
                vec![LifecycleEvent::Begin {
                    round_number: 1,
                    request_id: Some("idle-round-one".into()),
                }]
            };
            assert_eq!(lifecycle, expected, "completed={completed}");
            assert_eq!(machine.open_round(), (!completed).then_some(1));
        }
    }

    #[tokio::test]
    async fn recovery_scopes_codex_children_to_a_new_turn_after_durable_idle() {
        use serde_json::json;

        let dir = private_tempdir();
        let path = dir.path().join("events.jsonl");
        let history = [
            json!({"id":1,"result":{}}),
            json!({"id":2,"result":{"thread":{"id":"t"}}}),
            json!({"id":3,"result":{"turn":{"id":"one"}}}),
            json!({"method":"item/completed","params":{"threadId":"t","item":{
                "type":"collabAgentToolCall","senderThreadId":"t","receiverThreadIds":["old"]}}}),
            json!({"method":"turn/completed","params":{"threadId":"t","turn":{"id":"one","status":"interrupted"}}}),
        ];
        let mut bytes: Vec<u8> = history.iter().flat_map(super::super::codec::line).collect();
        let boundary = bytes.len() as u64;
        let new_turn = [
            json!({"id":4,"result":{"turn":{"id":"two"}}}),
            json!({"method":"turn/completed","params":{"threadId":"t","turn":{"id":"two","status":"completed"}}}),
        ];
        bytes.extend(new_turn.iter().flat_map(super::super::codec::line));
        write_events(&path, &bytes);

        let mut round = LocalRound::new(1, 1);
        round.start_offset = Some(0);
        round.ended_at_ms = Some(2);
        round.end_offset = Some(boundary);

        let mut queue = LifecycleQueue::default();
        let request = protocol::TaskControlPayload {
            task_id: TaskId::new("4QWFZ2T2MR7907R3").unwrap(),
            request_id: "codex-round-two".into(),
            operation: protocol::ControlOperation::Append,
            message: Some("continue".into()),
            after_round: Some(1),
        };
        assert!(queue.recent.reserve(&request, None, 2).is_none());
        queue.recent.record(
            &request.request_id,
            protocol::ControlAnswer {
                outcome: protocol::ControlOutcome::Accepted,
                reason: None,
                round_number: Some(2),
                starts_round: true,
            },
        );

        let surface = recover_surface(
            HarnessKind::Codex,
            dir.path(),
            &path,
            None,
            CompletionPolicy::Manual,
            &[round],
            &queue,
        )
        .await
        .unwrap();
        assert_eq!(surface.follow_offset, bytes.len() as u64);
        assert!(surface
            .replay
            .iter()
            .all(|(span, _)| span.start >= boundary));

        let mut machine = surface.machine;
        let mut lifecycle = Vec::new();
        for (span, events) in surface.replay {
            machine.observe(span);
            for event in events {
                lifecycle.extend(machine.native(event).into_iter().filter_map(|action| {
                    if let Action::Lifecycle { event, .. } = action {
                        Some(event)
                    } else {
                        None
                    }
                }));
            }
        }
        assert_eq!(
            lifecycle,
            vec![
                LifecycleEvent::Begin {
                    round_number: 2,
                    request_id: Some("codex-round-two".into()),
                },
                LifecycleEvent::Settle {
                    round_number: 2,
                    reason: RoundEndReason::Idle,
                },
            ]
        );
        assert_eq!(machine.open_round(), None);
        assert!(machine.control_available());

        let mut codec = surface.codec.unwrap();
        let events = codec
            .decode_value(
                &json!({"method":"item/completed","params":{"threadId":"t","item":{
                "type":"collabAgentToolCall","senderThreadId":"t","receiverThreadIds":["new"]}}}),
            )
            .events;
        assert_eq!(events, [Native::ChildAgentsChanged { active: 1 }]);
    }

    #[tokio::test]
    async fn recovered_acp_startup_reconciles_silence_and_replays_a_real_rejection() {
        use serde_json::json;
        let dir = private_tempdir();
        let path = dir.path().join("events.jsonl");
        let mut bytes = super::super::codec::line(&json!({"id":1,"result":{"protocolVersion":1}}));
        bytes.extend(super::super::codec::line(
            &json!({"id":2,"result":{"sessionId":"s"}}),
        ));
        for rejected in [false, true] {
            if rejected {
                bytes.extend(super::super::codec::line(
                    &json!({"id":3,"error":{"message":"declined"}}),
                ));
            }
            write_events(&path, &bytes);
            let surface = recover_surface(
                HarnessKind::Acp,
                dir.path(),
                &path,
                None,
                CompletionPolicy::Manual,
                &[],
                &LifecycleQueue::default(),
            )
            .await
            .unwrap();
            let mut machine = surface.machine;
            let mut actions = Vec::new();
            for (span, events) in surface.replay {
                machine.observe(span);
                for event in events {
                    actions.extend(machine.native(event));
                }
            }
            actions.extend(machine.resume_drain());
            let Action::Arm {
                timer: timer @ Timer::Reconcile(_),
                ..
            } = actions[0]
            else {
                panic!()
            };
            if rejected {
                assert!(matches!(
                    &actions[1..],
                    [Action::Lifecycle {
                        event: LifecycleEvent::Rejected { request_id: None },
                        ..
                    }]
                ));
                assert!(machine.timer(timer).is_empty());
            } else {
                assert_eq!(actions.len(), 1);
                assert!(matches!(
                    machine.timer(timer).as_slice(),
                    [
                        Action::CloseStdin,
                        Action::Arm {
                            timer: Timer::CloseGrace,
                            ..
                        }
                    ]
                ));
            }
            assert_eq!(machine.open_round(), None);
        }
    }

    #[tokio::test]
    async fn child_agents_in_the_replay_window_do_not_seed_the_initial_machine() {
        let dir = private_tempdir();
        let path = dir.path().join("events.jsonl");
        let records = [
            serde_json::json!({"type": "assistant"}),
            serde_json::json!({
                "type": "system", "subtype": "task_started", "task_id": "agent",
                "task_type": "local_agent", "is_backgrounded": true,
            }),
        ];
        write_events(
            &path,
            records
                .iter()
                .flat_map(super::super::codec::line)
                .collect::<Vec<_>>(),
        );
        let mut surface = recover_surface(
            HarnessKind::Claude,
            dir.path(),
            &path,
            None,
            CompletionPolicy::Manual,
            &[LocalRound::new(1, 1)],
            &LifecycleQueue::default(),
        )
        .await
        .unwrap();
        assert!(!surface.machine.children_pending());
        for (span, events) in surface.replay {
            surface.machine.observe(span);
            for event in events {
                surface.machine.native(event);
            }
        }
        assert!(surface.machine.children_pending());
    }

    #[tokio::test]
    async fn an_interrupted_round_cannot_seed_children_into_idle_or_a_later_round() {
        use serde_json::json;
        let dir = private_tempdir();
        let path = dir.path().join("events.jsonl");
        let history = [
            json!({"id":1,"result":{}}),
            json!({"id":2,"result":{"thread":{"id":"t"}}}),
            json!({"id":3,"result":{"turn":{"id":"one"}}}),
            json!({"method":"item/completed","params":{"threadId":"t","item":{
                "type":"collabAgentToolCall","senderThreadId":"t","receiverThreadIds":["old"]}}}),
            json!({"method":"turn/completed","params":{"threadId":"t","turn":{"id":"one","status":"interrupted"}}}),
        ];
        let mut bytes: Vec<u8> = history.iter().flat_map(super::super::codec::line).collect();
        let mut first = LocalRound::new(1, 1);
        first.ended_at_ms = Some(2);
        first.end_offset = Some(bytes.len() as u64);
        let mut rounds = vec![first];
        let mut second = LocalRound::new(2, 3);
        second.start_offset = Some(bytes.len() as u64);
        for idle in [true, false] {
            if !idle {
                rounds.push(second.clone());
                bytes.extend(super::super::codec::line(
                    &json!({"id":4,"result":{"turn":{"id":"two"}}}),
                ));
            }
            write_events(&path, &bytes);
            let surface = recover_surface(
                HarnessKind::Codex,
                dir.path(),
                &path,
                None,
                CompletionPolicy::Manual,
                &rounds,
                &LifecycleQueue::default(),
            )
            .await
            .unwrap();
            assert!(!surface.machine.children_pending());
            if !idle {
                let mut codec = surface.codec.unwrap();
                let events = codec.decode_value(&json!({"method":"item/completed","params":{"threadId":"t","item":{
                    "type":"collabAgentToolCall","senderThreadId":"t","receiverThreadIds":["new"]}}})).events;
                assert_eq!(events, [Native::ChildAgentsChanged { active: 1 }]);
            }
        }
    }

    #[tokio::test]
    async fn recovery_resets_codex_children_when_the_new_turn_has_no_record_yet() {
        use serde_json::json;

        let dir = private_tempdir();
        let path = dir.path().join("events.jsonl");
        let history = [
            json!({"id":1,"result":{}}),
            json!({"id":2,"result":{"thread":{"id":"t"}}}),
            json!({"id":3,"result":{"turn":{"id":"one"}}}),
            json!({"method":"item/completed","params":{"threadId":"t","item":{
                "type":"collabAgentToolCall","senderThreadId":"t","receiverThreadIds":["old"]}}}),
            json!({"method":"turn/completed","params":{"threadId":"t","turn":{"id":"one","status":"interrupted"}}}),
        ];
        let bytes: Vec<u8> = history.iter().flat_map(super::super::codec::line).collect();
        write_events(&path, &bytes);

        let mut round = LocalRound::new(1, 1);
        round.start_offset = Some(0);
        round.ended_at_ms = Some(2);
        round.end_offset = Some(bytes.len() as u64);

        let mut queue = LifecycleQueue::default();
        let request = protocol::TaskControlPayload {
            task_id: TaskId::new("4QWFZ2T2MR7907R3").unwrap(),
            request_id: "codex-round-two".into(),
            operation: protocol::ControlOperation::Append,
            message: Some("continue".into()),
            after_round: Some(1),
        };
        assert!(queue.recent.reserve(&request, None, 2).is_none());
        queue.recent.record(
            &request.request_id,
            protocol::ControlAnswer {
                outcome: protocol::ControlOutcome::Accepted,
                reason: None,
                round_number: Some(2),
                starts_round: true,
            },
        );

        let surface = recover_surface(
            HarnessKind::Codex,
            dir.path(),
            &path,
            None,
            CompletionPolicy::Manual,
            &[round],
            &queue,
        )
        .await
        .unwrap();
        assert!(surface.replay.is_empty());

        let mut codec = surface.codec.unwrap();
        let events = codec
            .decode_value(
                &json!({"method":"item/completed","params":{"threadId":"t","item":{
                "type":"collabAgentToolCall","senderThreadId":"t","receiverThreadIds":["new"]}}}),
            )
            .events;
        assert_eq!(events, [Native::ChildAgentsChanged { active: 1 }]);
    }

    #[tokio::test]
    async fn recovery_drains_only_proven_closing_boundaries_before_and_after_ack() {
        use CompletionPolicy::{Auto, Manual};
        use LifecycleEvent::{Begin, Closing, Rejected, Settle};
        let begin = Begin {
            round_number: 1,
            request_id: None,
        };
        let idle = Settle {
            round_number: 1,
            reason: RoundEndReason::Idle,
        };
        let interrupted = Settle {
            round_number: 1,
            reason: RoundEndReason::Interrupted,
        };
        let rejected = Rejected { request_id: None };
        for (policy, events, drain) in [
            (Auto, vec![begin.clone(), idle.clone()], true),
            (Manual, vec![begin.clone(), idle], false),
            (Auto, vec![begin, interrupted], false),
            (Manual, vec![rejected.clone()], false),
            (Auto, vec![rejected.clone()], true),
            (Manual, vec![rejected, Closing], true),
            // An unconfirmed startup might still have work to drain.
            (Manual, vec![Closing], false),
        ] {
            let dir = private_tempdir();
            let mut record = LocalTaskRecord::new(
                TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
                SlotId::new("slot-1"),
                ExecutorKind::Pi,
                dir.path().into(),
            );
            record.task_definition = Some(
                serde_json::from_value(serde_json::json!({
                    "title":"test", "prompt":"prompt", "execution":{"completionPolicy":policy}
                }))
                .unwrap(),
            );
            for event in &events {
                match event {
                    Begin { .. } => record.rounds.push(LocalRound::new(1, 1)),
                    Settle { .. } => record.rounds[0].ended_at_ms = Some(2),
                    _ => {}
                }
                record.enqueue_driver_event(event.clone(), 2);
            }
            for acked in [false, true] {
                if acked {
                    while let Some(report) = record.lifecycle.head() {
                        record.lifecycle.acknowledge(report.seq);
                    }
                }
                let bytes = serde_json::to_vec(&record.lifecycle).unwrap();
                let queue: LifecycleQueue = serde_json::from_slice(&bytes).unwrap();
                let mut machine = recover_surface(
                    HarnessKind::Pi,
                    dir.path(),
                    &record.events_path(),
                    None,
                    policy,
                    &record.rounds,
                    &queue,
                )
                .await
                .unwrap()
                .machine;
                let actions = machine.resume_drain();
                if drain {
                    assert!(
                        matches!(
                            &actions[..],
                            [
                                Action::CloseStdin,
                                Action::Arm {
                                    timer: Timer::CloseGrace,
                                    ..
                                }
                            ]
                        ),
                        "{policy:?} {events:?} acked={acked}: {actions:?}"
                    );
                    assert!(!machine.control_available());
                    assert!(machine.resume_drain().is_empty());
                } else {
                    assert!(actions.is_empty(), "{policy:?} {events:?}: {actions:?}");
                    assert_eq!(machine.control_available(), !events.contains(&Closing));
                }
            }
        }
    }

    #[tokio::test]
    async fn symlinked_events_cannot_seed_recovery_from_a_sibling() {
        use std::os::unix::fs::symlink;

        let dir = private_tempdir();
        let sibling = dir.path().join("sibling.jsonl");
        let path = dir.path().join("events.jsonl");
        write_events(&sibling, b"");
        symlink(&sibling, &path).unwrap();

        assert!(recover_surface(
            HarnessKind::Pi,
            dir.path(),
            &path,
            None,
            CompletionPolicy::Manual,
            &[],
            &LifecycleQueue::default(),
        )
        .await
        .is_err());
    }

    #[tokio::test]
    async fn fifo_events_do_not_wedge_recovery() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        use std::time::Duration;

        let dir = private_tempdir();
        let path = dir.path().join("events.jsonl");
        let path_c = CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: `path_c` is a valid NUL-terminated path in a live temporary directory.
        assert_eq!(unsafe { libc::mkfifo(path_c.as_ptr(), 0o600) }, 0);

        let recovered = tokio::time::timeout(
            Duration::from_secs(2),
            recover_surface(
                HarnessKind::Pi,
                dir.path(),
                &path,
                None,
                CompletionPolicy::Manual,
                &[],
                &LifecycleQueue::default(),
            ),
        )
        .await
        .expect("recovery must reject a FIFO without blocking");
        assert!(recovered.is_err());
    }
}
