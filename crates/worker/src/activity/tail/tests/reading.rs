use super::*;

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
