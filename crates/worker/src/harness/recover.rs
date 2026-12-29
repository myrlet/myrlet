//! Rebuild a live driver's native protocol state from the durable Task record and the
//! per-Task shim socket after a Worker restart.

use std::io;
use std::path::Path;

use protocol::CompletionPolicy;

use crate::task_store::{LifecycleQueue, LocalRound};

use super::codec::{Codec, RecoveryCodec};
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
pub(crate) async fn recover_surface(
    kind: HarnessKind,
    task_dir: &Path,
    events_path: &Path,
    model: Option<&str>,
    completion_policy: CompletionPolicy,
    rounds: &[LocalRound],
    lifecycle: &LifecycleQueue,
) -> io::Result<RecoveredSurface> {
    use tokio::io::AsyncReadExt;

    let open_round = rounds
        .iter()
        .rev()
        .find(|round| round.ended_at_ms.is_none());
    let replay_from = match open_round {
        Some(round) => Some(round.start_offset.unwrap_or(0)),
        None if rounds.is_empty() => Some(0),
        None => rounds.last().and_then(|round| round.end_offset),
    };
    let next_round = open_round.map_or_else(
        || {
            rounds
                .last()
                .map_or(1, |round| round.number.saturating_add(1))
        },
        |round| round.number.saturating_add(1),
    );
    // Zero Rounds alone cannot distinguish a prompt awaiting evidence from a
    // definitive rejection. Only the latter is already safe to drain on Close.
    let startup_active = rounds.is_empty() && !lifecycle.startup_rejected;
    let mut file = match tokio::fs::File::open(events_path).await {
        Ok(file) => Some(file),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let mut framer = Framer::new(0);
    let next_op = super::codec::recovered_id_base(0) as u64;
    let startup = (matches!(kind, HarnessKind::Acp) && startup_active).then_some(next_op);
    let mut recovery = RecoveryCodec::new(kind, task_dir, model, startup);
    let mut replay = Vec::new();
    let mut follow_offset = 0;
    let mut capabilities = None;
    let mut opening_boundary = match open_round {
        Some(round) => round.start_offset,
        None => replay_from,
    };

    if let Some(file) = file.as_mut() {
        let mut chunk = vec![0_u8; 64 * 1024];
        loop {
            let read = file.read(&mut chunk).await?;
            if read == 0 {
                break;
            }
            for record in framer.push(&chunk[..read]) {
                if opening_boundary == Some(record.start) {
                    recovery.begin_round();
                    opening_boundary = None;
                }
                let events = record
                    .bytes
                    .as_deref()
                    .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(bytes).ok())
                    .map(|value| recovery.decode(&value))
                    .unwrap_or_default();
                for event in &events {
                    if let Native::Capabilities { steer, interrupt } = event {
                        capabilities = Some((*steer, *interrupt));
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

    // A Round can open from an idle Append before the Harness writes its first
    // native record. Reset at the boundary even when replay found no record at it,
    // so the previous Round's child bookkeeping cannot survive into the new Round.
    if opening_boundary.is_some() {
        recovery.begin_round();
    }

    let pending_idle_request = (open_round.is_none() && !startup_active)
        .then(|| lifecycle.pending_round_start(next_round))
        .flatten();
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
    if startup.is_some() && codec.is_some() {
        machine.resume_startup();
    }
    if let Some(request_id) = pending_idle_request {
        machine.resume_idle_request(request_id.to_owned());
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

    #[tokio::test]
    async fn interrupted_control_stays_uncertain_after_recovery() {
        use protocol::{ControlOperation, ControlOutcome, ControlReason, TaskControlPayload};

        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        let records = [
            json!({"id":1,"result":{"protocolVersion":1}}),
            json!({"id":2,"result":{"sessionId":"s"}}),
            json!({"id":3,"result":{}}),
        ];
        std::fs::write(
            &path,
            records
                .iter()
                .flat_map(super::super::codec::line)
                .collect::<Vec<_>>(),
        )
        .unwrap();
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
            let dir = tempfile::tempdir().unwrap();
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
            std::fs::write(&path, &bytes).unwrap();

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
    async fn recovery_keeps_an_unchanged_idle_execution_idle() {
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        let first = [
            json!({"type": "system", "subtype": "init"}),
            json!({"type": "result", "subtype": "success", "is_error": false, "result": "one"}),
        ];
        let bytes: Vec<u8> = first.iter().flat_map(super::super::codec::line).collect();
        std::fs::write(&path, &bytes).unwrap();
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
            let dir = tempfile::tempdir().unwrap();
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
            std::fs::write(&path, &bytes).unwrap();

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

        let dir = tempfile::tempdir().unwrap();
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
        std::fs::write(&path, &bytes).unwrap();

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
        let dir = tempfile::tempdir().unwrap();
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
            std::fs::write(&path, &bytes).unwrap();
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
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        let records = [
            serde_json::json!({"type": "assistant"}),
            serde_json::json!({
                "type": "system", "subtype": "task_started", "task_id": "agent",
                "task_type": "local_agent", "is_backgrounded": true,
            }),
        ];
        std::fs::write(
            &path,
            records
                .iter()
                .flat_map(super::super::codec::line)
                .collect::<Vec<_>>(),
        )
        .unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
            std::fs::write(&path, &bytes).unwrap();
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

        let dir = tempfile::tempdir().unwrap();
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
        std::fs::write(&path, &bytes).unwrap();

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
            let dir = tempfile::tempdir().unwrap();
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
}
