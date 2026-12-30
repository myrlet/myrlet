use super::*;

use super::super::checkpoint::{MAX_CHECKPOINT_BYTES, MAX_CORRELATION_ENTRIES};

fn checkpoint_dir() -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    directory
}

#[test]
fn a_private_checkpoint_round_trips() {
    let directory = checkpoint_dir();
    let path = directory.path().join("activity.json");
    let mut checkpoint = ActivityCheckpoint::fresh();
    checkpoint.offset = 42;
    checkpoint.next_seq = 7;
    checkpoint.tool_metrics_tracked = true;

    save_activity_checkpoint(&path, &checkpoint).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert_eq!(load_activity_checkpoint(&path).unwrap(), checkpoint);
}

#[test]
fn high_unique_id_checkpoint_round_trips_within_the_size_bound() {
    let (_temp, events) = event_path();
    let item_count = MAX_CORRELATION_ENTRIES + 32;
    for index in 0..item_count {
        append(
            &events,
            &json!({
                "method": "item/completed",
                "params": {
                    "threadId": "th",
                    "turnId": "tu",
                    "item": {
                        "id": format!("message-{index:05}"),
                        "type": "agentMessage",
                        "text": format!("message {index}")
                    }
                }
            }),
        );
        append(
            &events,
            &json!({
                "method": "item/started",
                "params": {
                    "threadId": "th",
                    "turnId": "tu",
                    "item": {
                        "id": format!("pending-{index:05}"),
                        "type": "agentMessage",
                        "text": format!("pending {index}")
                    }
                }
            }),
        );
    }
    let mut tailer = fresh_tailer(HarnessKind::Codex);
    let batch = tailer.poll(&events);
    assert_eq!(batch.items.len(), item_count * 2);

    let checkpoint = tailer.checkpoint();
    assert_eq!(checkpoint.pending.len(), MAX_CORRELATION_ENTRIES);
    assert_eq!(checkpoint.omitted_pending_correlations, 32);
    assert_eq!(checkpoint.terminal.len(), MAX_CORRELATION_ENTRIES);
    assert_eq!(checkpoint.omitted_terminal_correlations, 32);
    let serialized_bytes = serde_json::to_vec(&checkpoint).unwrap();
    assert!(
        serialized_bytes.len() <= MAX_CHECKPOINT_BYTES,
        "checkpoint is {} bytes",
        serialized_bytes.len()
    );

    let restored = persist_checkpoint(&checkpoint);
    assert_eq!(restored.pending.len(), MAX_CORRELATION_ENTRIES);
    assert_eq!(restored.omitted_pending_correlations, 32);
    assert_eq!(restored.terminal.len(), MAX_CORRELATION_ENTRIES);
    assert_eq!(restored.omitted_terminal_correlations, 32);
}

#[test]
fn oversized_terminal_keys_are_trimmed_into_an_explicit_omitted_count() {
    let directory = checkpoint_dir();
    let path = directory.path().join("activity.json");
    let mut checkpoint = ActivityCheckpoint::fresh();
    let total = MAX_CORRELATION_ENTRIES;
    checkpoint.terminal = (0..total)
        .map(|seq| TerminalCorrelation {
            key: format!("{seq:04}-{}", "k".repeat(2048)),
            seq: seq as u64,
        })
        .collect();

    save_activity_checkpoint(&path, &checkpoint).unwrap();
    assert!(std::fs::metadata(&path).unwrap().len() <= MAX_CHECKPOINT_BYTES as u64);
    let restored = load_activity_checkpoint(&path).unwrap();
    assert!(!restored.terminal.is_empty());
    assert!(restored.terminal.len() < total);
    assert_eq!(
        restored.terminal.len() as u64 + restored.omitted_terminal_correlations,
        total as u64
    );
    assert_eq!(
        restored
            .terminal
            .last()
            .map(|entry| entry.seq)
            .unwrap_or_default(),
        (total - 1) as u64,
        "the newest tombstone is preserved"
    );

    save_activity_checkpoint(&path, &restored).unwrap();
    assert_eq!(load_activity_checkpoint(&path).unwrap(), restored);
}

#[test]
fn oversized_pending_payloads_become_explicit_omitted_items() {
    let directory = checkpoint_dir();
    let path = directory.path().join("activity.json");
    let mut checkpoint = ActivityCheckpoint::fresh();
    for index in 0..70 {
        let mut item = protocol::ActivityItem::new(
            index,
            protocol::ActivityData::Message(protocol::MessageData {
                role: protocol::MessageRole::Assistant,
                status: ActivityStatus::Running,
                text: "x".repeat(64 * 1024),
                is_synthetic: None,
            }),
        );
        item.round_number = Some(2);
        item.source_type = Some("assistant".to_owned());
        item.source_subtype = Some("text".to_owned());
        item.source_id = Some(format!("message-{index}"));
        item.parent_seq = Some(index.saturating_sub(1));
        item.timestamp_ms = Some(10_000 + index as i64);
        item.received_at_ms = Some(20_000 + index as i64);
        checkpoint.pending.push(PendingCorrelation {
            key: format!("message-{index}"),
            item,
        });
    }

    save_activity_checkpoint(&path, &checkpoint).unwrap();
    assert!(std::fs::metadata(&path).unwrap().len() <= MAX_CHECKPOINT_BYTES as u64);
    let restored = load_activity_checkpoint(&path).unwrap();
    assert_eq!(restored.pending.len(), checkpoint.pending.len());
    assert_eq!(
        restored
            .pending
            .iter()
            .map(|entry| (entry.key.as_str(), entry.item.seq))
            .collect::<Vec<_>>(),
        checkpoint
            .pending
            .iter()
            .map(|entry| (entry.key.as_str(), entry.item.seq))
            .collect::<Vec<_>>()
    );
    assert!(
        restored.pending.iter().any(|entry| matches!(
            &entry.item.data,
            protocol::ActivityData::Omitted(data) if data.omitted_bytes > 0
        )),
        "overflowing correlation payloads must remain explicit omitted items"
    );
    for (original, restored) in checkpoint.pending.iter().zip(&restored.pending) {
        assert_eq!(restored.key, original.key);
        assert_eq!(restored.item.seq, original.item.seq);
        assert_eq!(restored.item.round_number, original.item.round_number);
        assert_eq!(restored.item.source_type, original.item.source_type);
        assert_eq!(restored.item.source_subtype, original.item.source_subtype);
        assert_eq!(restored.item.source_id, original.item.source_id);
        assert_eq!(restored.item.parent_seq, original.item.parent_seq);
        assert_eq!(restored.item.timestamp_ms, original.item.timestamp_ms);
        assert_eq!(restored.item.received_at_ms, original.item.received_at_ms);
    }
}

#[test]
fn an_oversized_checkpoint_is_refused_without_replacing_the_prior_file() {
    let directory = checkpoint_dir();
    let path = directory.path().join("activity.json");
    let mut at_limit = ActivityCheckpoint::fresh();
    at_limit.offset = 42;
    at_limit.next_seq = 7;
    at_limit.tool_metrics_tracked = true;
    at_limit.facts.model = Some(String::new());
    let base_len = serde_json::to_vec(&at_limit).unwrap().len();
    at_limit.facts.model = Some("m".repeat(MAX_CHECKPOINT_BYTES - base_len));
    assert_eq!(
        serde_json::to_vec(&at_limit).unwrap().len(),
        MAX_CHECKPOINT_BYTES
    );

    save_activity_checkpoint(&path, &at_limit).unwrap();
    let prior_bytes = std::fs::read(&path).unwrap();
    assert_eq!(prior_bytes.len(), MAX_CHECKPOINT_BYTES);
    assert_eq!(load_activity_checkpoint(&path).unwrap(), at_limit);

    let mut oversized = at_limit.clone();
    oversized.facts.model.as_mut().unwrap().push('m');
    let error = save_activity_checkpoint(&path, &oversized).unwrap_err();
    assert!(error.contains("exceeds"), "{error}");
    assert_eq!(
        std::fs::read(&path).unwrap(),
        prior_bytes,
        "a refused candidate must leave the previous checkpoint intact"
    );
    assert_eq!(load_activity_checkpoint(&path).unwrap(), at_limit);
}

#[test]
fn checkpoint_compacts_pending_then_trims_terminal_tombstones_to_fit() {
    let directory = checkpoint_dir();
    let path = directory.path().join("activity.json");
    let mut checkpoint = ActivityCheckpoint::fresh();
    checkpoint.next_seq = 1;
    for index in 0..70u64 {
        checkpoint.pending.push(PendingCorrelation {
            key: format!("pending-{index}"),
            item: protocol::ActivityItem::new(
                index,
                protocol::ActivityData::Message(protocol::MessageData {
                    role: protocol::MessageRole::Assistant,
                    status: ActivityStatus::Running,
                    text: "x".repeat(64 * 1024),
                    is_synthetic: None,
                }),
            ),
        });
    }
    let total_terminal = MAX_CORRELATION_ENTRIES;
    checkpoint.terminal = (0..total_terminal)
        .map(|seq| TerminalCorrelation {
            key: format!("terminal-{seq:04}-{}", "k".repeat(1200)),
            seq: (100 + seq) as u64,
        })
        .collect();

    save_activity_checkpoint(&path, &checkpoint).unwrap();
    assert!(std::fs::metadata(&path).unwrap().len() <= MAX_CHECKPOINT_BYTES as u64);
    let restored = load_activity_checkpoint(&path).unwrap();
    assert_eq!(restored.pending.len(), checkpoint.pending.len());
    assert!(
        restored
            .pending
            .iter()
            .any(|entry| matches!(&entry.item.data, protocol::ActivityData::Omitted(_))),
        "pending payloads are compacted before terminal tombstones are dropped"
    );
    assert!(
        restored.terminal.len() < total_terminal,
        "terminal trimming is still needed after pending compaction"
    );
    assert_eq!(
        restored.terminal.len() as u64 + restored.omitted_terminal_correlations,
        total_terminal as u64
    );
    assert_eq!(
        restored.terminal.last().map(|entry| entry.seq),
        Some((100 + total_terminal - 1) as u64),
        "the newest tombstone is retained"
    );

    save_activity_checkpoint(&path, &restored).unwrap();
    assert_eq!(load_activity_checkpoint(&path).unwrap(), restored);
}

#[test]
fn a_corrupt_checkpoint_is_rejected_and_a_missing_one_starts_empty() {
    let directory = checkpoint_dir();
    let path = directory.path().join("activity.json");
    assert_eq!(
        load_activity_checkpoint(&path).unwrap(),
        ActivityCheckpoint::fresh()
    );
    protocol::write_private_file_atomic(&path, b"{not-json").unwrap();
    let error = load_activity_checkpoint(&path).unwrap_err();
    assert!(error.contains("corrupt Activity checkpoint"), "{error}");
    protocol::write_private_file_atomic(
        &path,
        br#"{"offset":10,"nextSeq":5,"pending":[],"facts":{},"unexpected":true}"#,
    )
    .unwrap();
    let error = load_activity_checkpoint(&path).unwrap_err();
    assert!(error.contains("corrupt Activity checkpoint"), "{error}");
}

#[test]
fn an_oversized_checkpoint_is_rejected() {
    let directory = checkpoint_dir();
    let path = directory.path().join("activity.json");
    let mut bytes = vec![b' '; MAX_CHECKPOINT_BYTES + 1];
    bytes.extend_from_slice(&serde_json::to_vec(&ActivityCheckpoint::fresh()).unwrap());
    protocol::write_private_file_atomic(&path, &bytes).unwrap();

    let error = load_activity_checkpoint(&path).unwrap_err();
    assert!(error.contains("exceeds"), "{error}");
}

#[cfg(unix)]
#[test]
fn a_symlinked_checkpoint_is_rejected() {
    let directory = checkpoint_dir();
    let target = directory.path().join("target.json");
    let link = directory.path().join("activity.json");
    save_activity_checkpoint(&target, &ActivityCheckpoint::fresh()).unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let error = load_activity_checkpoint(&link).unwrap_err();
    assert!(
        error.contains("could not read Activity checkpoint"),
        "{error}"
    );
}

#[cfg(unix)]
#[test]
fn a_fifo_checkpoint_is_rejected_without_blocking() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    use std::sync::mpsc;
    use std::time::Duration;

    let directory = checkpoint_dir();
    let path = directory.path().join("activity.json");
    let path_c = CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: `path_c` is a valid NUL-terminated path in a live temporary directory.
    assert_eq!(unsafe { libc::mkfifo(path_c.as_ptr(), 0o600) }, 0);

    let (sender, receiver) = mpsc::channel();
    let read_path = path.clone();
    let reader = std::thread::spawn(move || {
        let _ = sender.send(load_activity_checkpoint(&read_path));
    });
    let result = receiver
        .recv_timeout(Duration::from_secs(2))
        .unwrap_or_else(|_| {
            // Release a regression that opened the FIFO before failing this test.
            let _writer = std::fs::OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&path);
            panic!("load_activity_checkpoint blocked on a FIFO");
        });
    reader.join().unwrap();

    let error = result.unwrap_err();
    assert!(error.contains("not a regular file"), "{error}");
}

#[test]
fn a_checkpoint_keeps_the_open_keys_and_next_seq() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Claude);
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"sleep"}}
        ]},"parent_tool_use_id":null}),
    );
    let batch = tailer.poll(&events);
    assert_eq!(batch.next_seq, 1);
    let checkpoint = tailer.checkpoint();
    assert_eq!(checkpoint.next_seq, 1);
    assert_eq!(checkpoint.pending.len(), 1);
    assert_eq!(checkpoint.pending[0].key, "tool:t1");
    assert_eq!(checkpoint.pending[0].item.seq, 0);
}

#[test]
fn pi_restart_does_not_duplicate_items() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Pi);
    append(&events, &json!({"type": "session", "id": "s"}));
    append(
        &events,
        &json!({"type": "message_end", "message": {
            "role": "assistant",
            "content": [{"type": "text", "text": "one"}],
            "model": "m"
        }}),
    );
    let first = drain(&mut tailer, &events);
    assert!(first
        .items
        .iter()
        .any(|item| matches!(item.data, protocol::ActivityData::Message(_))));
    // Restart with the accepted prefix, then observe a second turn.
    let mut resumed = ActivityTailer::new(HarnessKind::Pi, tailer.checkpoint());
    append(
        &events,
        &json!({"type": "message_end", "message": {
            "role": "assistant",
            "content": [{"type": "text", "text": "two"}],
            "model": "m"
        }}),
    );
    let next = drain(&mut resumed, &events);
    assert_eq!(next.items.len(), 1, "only the new message is uploaded");
    assert!(matches!(
        &next.items[0].data,
        ActivityData::Message(data) if data.text == "two"
    ));
}

#[test]
fn claude_restart_does_not_duplicate_items() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Claude);
    append(
        &events,
        &json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
    );
    append(
        &events,
        &json!({"type":"result","subtype":"success","is_error":false,"result":"one","session_id":"s",
                "usage":{"input_tokens":10,"output_tokens":2,"cache_read_input_tokens":4,"cache_creation_input_tokens":1}}),
    );
    let first = drain(&mut tailer, &events);
    assert!(
        first
            .items
            .iter()
            .all(|item| !matches!(item.data, ActivityData::Message(_))),
        "a result record is not an Activity message"
    );
    assert!(
        first
            .items
            .iter()
            .any(|item| matches!(item.data, ActivityData::Lifecycle(_))),
        "the init still opens its Session and Turn lifecycle items"
    );

    let mut resumed = ActivityTailer::new(HarnessKind::Claude, tailer.checkpoint());
    // A second turn's result adds no Activity message; the trailing text is not uploaded.
    append(
        &events,
        &json!({"type":"result","subtype":"success","is_error":false,"result":"two","session_id":"s",
                "usage":{"input_tokens":7,"output_tokens":3,"cache_read_input_tokens":2,"cache_creation_input_tokens":0}}),
    );
    let next = drain(&mut resumed, &events);
    assert!(next.items.is_empty());
    let finished = resumed.finish(&events);
    assert!(
        finished
            .items
            .iter()
            .all(|item| !matches!(item.data, protocol::ActivityData::Message(_))),
        "result records are not message items"
    );
}

#[test]
fn restart_before_the_accepted_prefix_does_not_drop_a_later_completion() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Claude);
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"long"}}
        ]},"parent_tool_use_id":null}),
    );
    let start = tailer.poll(&events);
    let seq = start.items[0].seq;

    let mut resumed = ActivityTailer::new(HarnessKind::Claude, tailer.checkpoint());
    append(
        &events,
        &json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"t1","content":"done","is_error":false}
        ]},"parent_tool_use_id":null}),
    );
    let done = resumed.poll(&events);
    assert_eq!(done.items.len(), 1);
    assert_eq!(
        done.items[0].seq, seq,
        "the completion reuses the accepted seq"
    );
    assert_eq!(status(&done.items[0]), Some(ActivityStatus::Completed));
}

#[test]
fn a_final_turn_failure_survives_restart_replay() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Codex);
    append(
        &events,
        &json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
    );
    append(
        &events,
        &json!({"method":"turn/completed","params":{"threadId":"th","turn":{"id":"tu","status":"failed","items":[],"error":{"message":"exhausted"}}}}),
    );
    let ended = tailer.finish(&events);
    assert!(ended.ended);
    assert_eq!(
        tailer.facts().end_outcome,
        Some(protocol::RunEndOutcome::Failed)
    );

    // A restarted Worker replays the accepted prefix and derives the same observation.
    let resumed = ActivityTailer::new(HarnessKind::Codex, tailer.checkpoint());
    assert_eq!(
        resumed.facts().end_outcome,
        Some(protocol::RunEndOutcome::Failed),
        "the outcome is reconstructed from durable evidence, not guessed"
    );
}

#[test]
fn an_inconclusive_ending_after_restart_reports_no_outcome() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Codex);
    append(
        &events,
        &json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
    );
    append(
        &events,
        &json!({"method":"turn/started","params":{"threadId":"th","turn":{"id":"tu","status":"inProgress","items":[]}}}),
    );
    tailer.poll(&events);
    assert!(tailer.checkpoint().offset > 0);
    let mut resumed = ActivityTailer::new(HarnessKind::Codex, tailer.checkpoint());
    // The process is gone: the open turn never completed, so there is no conclusive ending.
    resumed.finish(&events);
    assert_eq!(resumed.facts().end_outcome, None);
}

#[test]
fn acp_checkpoint_restore_suppresses_session_load_replay() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Acp);
    for record in [
        json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,
            "agentCapabilities":{"loadSession":true}}}),
        json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1"}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"one"}}}}),
        json!({"jsonrpc":"2.0","id":5,"result":{"stopReason":"end_turn"}}),
    ] {
        append(&events, &record);
    }
    let first = tailer.poll(&events);
    assert!(first
        .items
        .iter()
        .any(|item| matches!(&item.data, ActivityData::Message(data) if data.text == "one")));
    assert_eq!(
        tailer.facts().end_outcome,
        Some(protocol::RunEndOutcome::Completed)
    );
    let checkpoint = persist_checkpoint(&tailer.checkpoint());
    assert!(checkpoint.parser_state.is_some());

    let mut restored = ActivityTailer::new(HarnessKind::Acp, checkpoint);
    for record in [
        // Replayed history before the empty session/load response.
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"one"}}}}),
        json!({"jsonrpc":"2.0","id":7,"result":{}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"two"}}}}),
        json!({"jsonrpc":"2.0","id":8,"result":{"stopReason":"end_turn"}}),
    ] {
        append(&events, &record);
    }
    let second = restored.poll(&events);
    let messages: Vec<_> = second
        .items
        .iter()
        .filter_map(|item| match &item.data {
            ActivityData::Message(data) => Some(data.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        messages,
        ["two"],
        "replayed history is excluded after restore"
    );
    assert_eq!(
        restored.facts().end_outcome,
        Some(protocol::RunEndOutcome::Completed)
    );
}
