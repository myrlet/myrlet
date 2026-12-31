use super::*;

fn append_bytes(path: &Path, bytes: &[u8]) {
    use std::io::Write;

    let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    file.write_all(bytes).unwrap();
}

#[test]
fn partial_lines_are_deferred_and_a_persisted_offset_resumes() {
    let (_temp, events) = event_path();
    write_events(
        &events,
        "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"one\"}]},\"parent_tool_use_id\":null}\n{\"type\":\"assis",
    );
    let mut tailer = fresh_tailer(HarnessKind::Claude);
    let batch = tailer.poll(&events);
    assert_eq!(batch.items.len(), 1);
    assert_message(&batch.items[0], "one");
    let offset = batch.offset;

    write_events(
        &events,
        "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"one\"}]},\"parent_tool_use_id\":null}\n{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"two\"}]},\"parent_tool_use_id\":null}\n",
    );
    let checkpoint = ActivityCheckpoint {
        offset,
        next_seq: 1,
        ..ActivityCheckpoint::fresh()
    };
    let mut resumed = ActivityTailer::new(HarnessKind::Claude, checkpoint);
    let next = resumed.poll(&events);
    assert_eq!(next.items.len(), 1);
    assert_eq!(next.items[0].seq, 1);
    assert_message(&next.items[0], "two");

    let upload = ActivityUploadRequest {
        run: None,
        items: next.items,
    };
    assert!(serde_json::to_value(upload).unwrap()["items"].is_array());
}

#[test]
fn one_poll_reads_at_most_the_fixed_chunk_and_resumes_from_the_last_newline() {
    let (_temp, events) = event_path();
    let body = "x\n".repeat(POLL_READ_LIMIT as usize + 1);
    write_events(&events, &body);

    let mut offset = 0;
    let mut oversized_scan = None;
    let first = read_new_lines(&events, &mut offset, &mut oversized_scan, u64::MAX)
        .unwrap()
        .text
        .unwrap();
    assert!(
        offset <= POLL_READ_LIMIT,
        "one poll is bounded by the chunk"
    );
    assert!(offset > 0);
    assert!(first.ends_with('\n'), "the read stops at a complete line");

    let before = offset;
    let second = read_new_lines(&events, &mut offset, &mut oversized_scan, u64::MAX)
        .unwrap()
        .text
        .unwrap();
    assert!(
        offset > before,
        "the next poll resumes after the first chunk"
    );
    assert!(second.ends_with('\n'));
}

#[test]
fn a_read_error_is_returned_instead_of_looking_like_no_new_data() {
    let (_temp, events) = event_path();
    std::fs::create_dir(&events).unwrap();

    let mut offset = 0;
    let error = read_new_lines(&events, &mut offset, &mut None, u64::MAX)
        .expect_err("an unreadable events path is reported, not swallowed");
    assert_ne!(error.kind(), std::io::ErrorKind::NotFound);
    assert_eq!(
        offset, 0,
        "a failed read does not advance the candidate offset"
    );
}

#[test]
fn truncated_or_missing_events_preserve_the_resumed_checkpoint() {
    use std::io::ErrorKind;

    let (_temp, events) = event_path();
    write_events(&events, line("first"));
    let mut tailer = fresh_tailer(HarnessKind::Claude);
    tailer.poll(&events);
    let checkpoint = persist_checkpoint(&tailer.checkpoint());
    assert!(checkpoint.offset > 0);
    assert_eq!(checkpoint.next_seq, 1);

    let check_failure = |expected| {
        let mut offset = checkpoint.offset;
        let error = read_new_lines(&events, &mut offset, &mut None, u64::MAX).unwrap_err();
        assert_eq!(error.kind(), expected);
        assert_eq!(offset, checkpoint.offset);

        let mut resumed = ActivityTailer::new(HarnessKind::Claude, checkpoint.clone());
        assert!(!resumed.finish(&events).ended);
        assert_eq!(resumed.checkpoint(), checkpoint);
    };

    write_events(&events, "");
    check_failure(ErrorKind::UnexpectedEof);
    std::fs::remove_file(&events).unwrap();
    check_failure(ErrorKind::NotFound);
}

#[test]
fn a_final_read_error_is_retried_instead_of_ending() {
    let (_temp, events) = event_path();
    std::fs::create_dir(&events).unwrap();
    let mut tailer = fresh_tailer(HarnessKind::Claude);

    let failed = tailer.finish(&events);
    assert!(!failed.ended, "a failed final read is not EOF");
    assert_eq!(failed.offset, 0);

    std::fs::remove_dir(&events).unwrap();
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"sleep"}}
        ]},"parent_tool_use_id":null}),
    );
    let end = tailer.finish(&events);
    assert!(end.ended, "the retry reaches EOF and finalizes");
    assert_eq!(end.items.len(), 1);
    assert_eq!(end.items[0].seq, 0);
    assert_eq!(status(&end.items[0]), Some(ActivityStatus::Incomplete));
}

#[test]
fn oversized_partial_line_keeps_its_checkpoint_until_the_newline_arrives() {
    use std::io::Write;

    let (_temp, events) = event_path();
    write_events(&events, "x".repeat(POLL_READ_LIMIT as usize + 1));
    let mut tailer = fresh_tailer(HarnessKind::Claude);
    for _ in 0..2 {
        let batch = tailer.poll(&events);
        assert!(batch.items.is_empty());
        assert_eq!(
            batch.offset, 0,
            "partial oversized lines are not checkpointed"
        );
    }

    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&events)
        .unwrap();
    writeln!(file).unwrap();
    write!(file, "{}", line("later")).unwrap();

    let omitted = tailer.poll(&events);
    assert_eq!(omitted.items.len(), 1);
    assert_message(
        &omitted.items[0],
        "[record omitted by Worker: exceeds the 4 MiB event read limit]",
    );
    let checkpoint = tailer.checkpoint();
    assert_eq!(checkpoint.offset, POLL_READ_LIMIT + 2);

    let mut resumed = ActivityTailer::new(HarnessKind::Claude, checkpoint);
    let next = resumed.poll(&events);
    assert_eq!(next.items.len(), 1);
    assert_eq!(next.items[0].seq, 1);
    assert_message(&next.items[0], "later");
}

#[test]
fn malformed_utf8_does_not_shift_the_next_records_raw_boundary() {
    let (_temp, events) = event_path();
    let task = protocol::TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    // One invalid byte becomes a 3-byte U+FFFD in lossy decoded text, so decoded lengths
    // exceed raw `events.jsonl` byte offsets.
    let malformed = b"{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"bad\xff\"}]},\"parent_tool_use_id\":null}\n";
    write_events(&events, malformed);
    let round_one_end = malformed.len() as u64;
    let boundaries = Arc::new(RoundBoundaryStore::new());
    boundaries.begin(task.clone(), 1, 0);
    boundaries.settle(&task, 1, round_one_end);
    boundaries.begin(task.clone(), 2, round_one_end);
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&events)
            .unwrap();
        write!(file, "{}", line("after malformed")).unwrap();
    }
    boundaries.settle(&task, 2, std::fs::metadata(&events).unwrap().len());

    let mut tailer = fresh_tailer(HarnessKind::Claude)
        .with_task_id(task)
        .with_boundaries(boundaries);
    let batch = tailer.poll(&events);
    assert_eq!(batch.items.len(), 2, "{:?}", batch.items);
    assert!(matches!(
        &batch.items[0].data,
        ActivityData::Message(data) if data.text == "bad\u{fffd}"
    ));
    assert_eq!(batch.items[0].round_number, Some(1));
    assert!(matches!(
        &batch.items[1].data,
        ActivityData::Message(data) if data.text == "after malformed"
    ));
    assert_eq!(
        batch.items[1].round_number,
        Some(2),
        "the next record uses its raw byte offset, not the expanded lossy length"
    );
}

#[test]
fn symlinked_events_are_not_followed_to_a_sibling() {
    let (_temp, events) = event_path();
    let sibling = events.with_file_name("sibling.jsonl");
    write_events(&sibling, b"{\"type\":\"assistant\"}\n");
    std::os::unix::fs::symlink(&sibling, &events).unwrap();

    let mut offset = 0;
    assert!(
        read_new_lines(&events, &mut offset, &mut None, u64::MAX).is_err(),
        "a symlinked events file must fail closed"
    );
    assert_eq!(offset, 0, "a rejected read never advances the checkpoint");
}

#[test]
fn fifo_events_are_rejected_without_blocking() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    use std::sync::mpsc;

    let (_temp, events) = event_path();
    let path_c = CString::new(events.as_os_str().as_bytes()).unwrap();
    // SAFETY: `path_c` is a valid NUL-terminated path in a live temporary directory.
    assert_eq!(unsafe { libc::mkfifo(path_c.as_ptr(), 0o600) }, 0);

    let (sender, receiver) = mpsc::channel();
    let reader_path = events.clone();
    let reader = std::thread::spawn(move || {
        let mut offset = 0;
        let _ = sender.send(read_new_lines(
            &reader_path,
            &mut offset,
            &mut None,
            u64::MAX,
        ));
    });
    let result = receiver
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap_or_else(|_| {
            // Release a regression that opened the FIFO before failing this test.
            let _writer = std::fs::OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&events);
            panic!("read_new_lines blocked on a FIFO");
        });
    reader.join().unwrap();

    assert!(result.is_err());
}

#[test]
fn seq_stays_monotonic_across_partial_line_reads_and_restarts() {
    let (_temp, events) = event_path();
    let lines: Vec<String> = ["zero", "one", "two", "three", "four", "five"]
        .into_iter()
        .map(line)
        .collect();
    let split_two = lines[2].len() / 2;
    let split_four = lines[4].len() / 2;

    write_events(
        &events,
        format!("{}{}{}", lines[0], lines[1], &lines[2][..split_two]),
    );
    let mut tailer = fresh_tailer(HarnessKind::Claude);
    let first = tailer.poll(&events);
    let first_texts: Vec<_> = first
        .items
        .iter()
        .filter_map(|item| match &item.data {
            ActivityData::Message(data) => Some(data.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(first_texts, ["zero", "one"]);
    assert_eq!(
        first.items.iter().map(|item| item.seq).collect::<Vec<_>>(),
        [0, 1]
    );
    assert_eq!(first.next_seq, 2);
    let first_offset = (lines[0].len() + lines[1].len()) as u64;
    assert_eq!(first.offset, first_offset);

    let mut resumed = ActivityTailer::new(
        HarnessKind::Claude,
        persist_checkpoint(&tailer.checkpoint()),
    );
    append_bytes(
        &events,
        format!(
            "{}{}{}",
            &lines[2][split_two..],
            lines[3],
            &lines[4][..split_four]
        )
        .as_bytes(),
    );
    let second = resumed.poll(&events);
    let second_texts: Vec<_> = second
        .items
        .iter()
        .filter_map(|item| match &item.data {
            ActivityData::Message(data) => Some(data.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(second_texts, ["two", "three"]);
    assert_eq!(
        second.items.iter().map(|item| item.seq).collect::<Vec<_>>(),
        [2, 3]
    );
    assert_eq!(second.next_seq, 4);
    let second_offset = first_offset + (lines[2].len() + lines[3].len()) as u64;
    assert_eq!(second.offset, second_offset);

    let mut resumed = ActivityTailer::new(
        HarnessKind::Claude,
        persist_checkpoint(&resumed.checkpoint()),
    );
    append_bytes(
        &events,
        format!("{}{}", &lines[4][split_four..], lines[5]).as_bytes(),
    );
    let third = resumed.poll(&events);
    let third_texts: Vec<_> = third
        .items
        .iter()
        .filter_map(|item| match &item.data {
            ActivityData::Message(data) => Some(data.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(third_texts, ["four", "five"]);
    assert_eq!(
        third.items.iter().map(|item| item.seq).collect::<Vec<_>>(),
        [4, 5]
    );
    assert_eq!(third.next_seq, 6);
    assert_eq!(third.offset, std::fs::metadata(&events).unwrap().len());
    assert!(resumed.finish(&events).ended);
}

#[test]
fn oversized_partial_line_restart_omits_once_and_preserves_seq() {
    let (_temp, events) = event_path();
    let oversized_len = POLL_READ_LIMIT as usize + 1;
    write_events(&events, "x".repeat(oversized_len));

    let mut first = fresh_tailer(HarnessKind::Claude);
    let before_newline = first.poll(&events);
    assert!(before_newline.items.is_empty());
    assert_eq!(before_newline.offset, 0);
    let checkpoint = persist_checkpoint(&first.checkpoint());
    assert_eq!(checkpoint.offset, 0);
    assert_eq!(checkpoint.next_seq, 0);

    let mut restarted = ActivityTailer::new(HarnessKind::Claude, checkpoint);
    append_bytes(&events, format!("\n{}", line("after")).as_bytes());
    let scan = restarted.poll(&events);
    assert!(scan.items.is_empty());
    assert_eq!(scan.offset, 0);

    let omitted = restarted.poll(&events);
    assert_eq!(omitted.items.len(), 1);
    assert_eq!(omitted.items[0].seq, 0);
    assert!(matches!(
        &omitted.items[0].data,
        ActivityData::Message(data) if data.text.contains("record omitted by Worker")
    ));
    assert_eq!(omitted.offset, oversized_len as u64 + 1);
    assert_eq!(omitted.next_seq, 1);

    let after = restarted.poll(&events);
    assert_eq!(after.items.len(), 1);
    assert_eq!(after.items[0].seq, 1);
    assert_message(&after.items[0], "after");
    assert_eq!(after.offset, std::fs::metadata(&events).unwrap().len());
    assert_eq!(after.next_seq, 2);

    let mut restored = ActivityTailer::new(
        HarnessKind::Claude,
        persist_checkpoint(&restarted.checkpoint()),
    );
    let idle = restored.poll(&events);
    assert!(idle.items.is_empty());
    assert_eq!(idle.next_seq, 2);
}

#[cfg(unix)]
#[test]
fn symlinked_activity_directory_is_rejected_for_events_and_checkpoints() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let real = root.path().join("real");
    protocol::ensure_private_dir(&real).unwrap();
    let linked = root.path().join("linked");
    symlink(&real, &linked).unwrap();

    write_events(&real.join("events.jsonl"), line("private"));
    let linked_events = linked.join("events.jsonl");
    let mut offset = 0;
    assert!(
        read_new_lines(&linked_events, &mut offset, &mut None, u64::MAX).is_err(),
        "a symlinked activity directory must not redirect an events read"
    );
    assert_eq!(offset, 0);
    let mut tailer = fresh_tailer(HarnessKind::Claude);
    assert!(tailer.poll(&linked_events).items.is_empty());
    assert_eq!(tailer.checkpoint().offset, 0);

    save_activity_checkpoint(&real.join("activity.json"), &ActivityCheckpoint::fresh()).unwrap();
    assert!(
        load_activity_checkpoint(&linked.join("activity.json")).is_err(),
        "a symlinked activity directory must not redirect a checkpoint read"
    );
}
