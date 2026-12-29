use super::*;

#[test]
fn late_round_one_activity_stays_on_round_one_after_round_two_begins() {
    let (_temp, events) = event_path();
    let task = protocol::TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    let boundaries = Arc::new(RoundBoundaryStore::new());
    boundaries.begin(task.clone(), 1, 0);
    std::fs::write(&events, line("round one")).unwrap();
    let round_one_end = std::fs::metadata(&events).unwrap().len();
    boundaries.settle(&task, 1, round_one_end);
    boundaries.begin(task.clone(), 2, round_one_end);
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&events)
            .unwrap();
        write!(file, "{}", line("round two")).unwrap();
    }
    let round_two_end = std::fs::metadata(&events).unwrap().len();
    boundaries.settle(&task, 2, round_two_end);

    // Only now, after Round 2 has started and settled, does Activity parse Round 1's bytes.
    let mut tailer = fresh_tailer(HarnessKind::Claude)
        .with_task_id(task)
        .with_boundaries(boundaries);
    let batch = tailer.poll(&events);
    assert_eq!(
        batch
            .items
            .iter()
            .find(
                |item| matches!(&item.data, ActivityData::Message(data) if data.text == "round one")
            )
            .expect("round one item")
            .round_number,
        Some(1)
    );
    assert_eq!(
        batch
            .items
            .iter()
            .find(
                |item| matches!(&item.data, ActivityData::Message(data) if data.text == "round two")
            )
            .expect("round two item")
            .round_number,
        Some(2)
    );
    assert_eq!(
        batch.items.iter().map(|item| item.seq).collect::<Vec<_>>(),
        (0..batch.items.len() as u64).collect::<Vec<_>>(),
        "seq stays Task-global and is never reset per Round"
    );
}

#[test]
fn an_item_with_no_provable_round_stays_unattributed() {
    let (_temp, events) = event_path();
    let task = protocol::TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    std::fs::write(&events, line("before any round")).unwrap();
    let before_len = std::fs::metadata(&events).unwrap().len();
    // A collector starts after this line, so the first item cannot be proven into a Round.
    let boundaries = Arc::new(RoundBoundaryStore::new());
    boundaries.begin(task.clone(), 1, before_len);
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&events)
            .unwrap();
        write!(file, "{}", line("inside round one")).unwrap();
    }
    boundaries.settle(&task, 1, std::fs::metadata(&events).unwrap().len());

    // A collector bound to another Task is ignored entirely.
    boundaries.begin(
        protocol::TaskId::new("ZZZZZZZZZZZZZZZZ").unwrap(),
        3,
        before_len,
    );

    let mut tailer = fresh_tailer(HarnessKind::Claude)
        .with_task_id(task)
        .with_boundaries(boundaries);
    let batch = tailer.poll(&events);
    let before = batch
        .items
        .iter()
        .find(|item| matches!(&item.data, ActivityData::Message(data) if data.text == "before any round"))
        .expect("the unproven item is kept");
    assert_eq!(
        before.round_number, None,
        "never guessed from boundary time"
    );
    let inside = batch
        .items
        .iter()
        .find(|item| matches!(&item.data, ActivityData::Message(data) if data.text == "inside round one"))
        .expect("the covered item");
    assert_eq!(inside.round_number, Some(1));
    assert!(batch.items.iter().all(|item| item.round_number != Some(3)));
}

#[test]
fn restart_preserves_a_pending_items_round_after_the_next_round_begins() {
    let (_temp, events) = event_path();
    let task = protocol::TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    let boundaries = Arc::new(RoundBoundaryStore::new());
    boundaries.begin(task.clone(), 1, 0);
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"sleep"}}
        ]},"parent_tool_use_id":null}),
    );
    let round_one_end = std::fs::metadata(&events).unwrap().len();
    let mut tailer = fresh_tailer(HarnessKind::Claude)
        .with_task_id(task.clone())
        .with_boundaries(boundaries.clone());
    let first = tailer.poll(&events);
    assert_eq!(first.items[0].round_number, Some(1));
    let checkpoint = tailer.checkpoint();
    assert_eq!(checkpoint.pending.len(), 1);
    assert_eq!(checkpoint.pending[0].item.round_number, Some(1));
    assert_eq!(checkpoint.rounds.len(), 1);

    boundaries.settle(&task, 1, round_one_end);
    boundaries.begin(task.clone(), 2, round_one_end);
    append(
        &events,
        &json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"t1","content":"done","is_error":false}
        ]},"parent_tool_use_id":null}),
    );
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&events)
            .unwrap();
        write!(file, "{}", line("round two message")).unwrap();
    }
    boundaries.settle(&task, 2, std::fs::metadata(&events).unwrap().len());

    let mut resumed = ActivityTailer::new(HarnessKind::Claude, checkpoint)
        .with_task_id(task)
        .with_boundaries(boundaries);
    let next = resumed.poll(&events);
    let completion = next
        .items
        .iter()
        .find(|item| item.seq == 0)
        .expect("the pairing completion updates the existing seq");
    assert!(matches!(
        &completion.data,
        ActivityData::ToolCall(data) if data.status == ActivityStatus::Completed
    ));
    assert_eq!(
        completion.round_number,
        Some(1),
        "a restarted or replayed item keeps its first attribution"
    );
    let message = next
        .items
        .iter()
        .find(|item| matches!(&item.data, ActivityData::Message(data) if data.text == "round two message"))
        .expect("the new round item");
    assert_eq!(message.round_number, Some(2));
    assert_eq!(
        resumed.settled_tool_metrics(),
        vec![
            (
                1,
                RoundToolMetrics {
                    duration_ms: 0,
                    call_count: 1,
                    error_count: 0,
                },
            ),
            (2, RoundToolMetrics::default()),
        ],
        "a late completion stays in its immutable item Round; the next Round reports observed zero"
    );
}

#[test]
fn driver_boundary_publication_does_not_wait_for_activity_drain() {
    let store = Arc::new(RoundBoundaryStore::new());
    // Hold the receive-side lock as a slow Activity drain would; publisher uses only the
    // lock-free send side.
    let held = store.received.lock().unwrap();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let publisher = Arc::clone(&store);
    std::thread::spawn(move || {
        let task = protocol::TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
        publisher.begin(task.clone(), 1, 0);
        publisher.settle(&task, 1, 10);
        let _ = done_tx.send(());
    });
    done_rx
        .recv_timeout(std::time::Duration::from_secs(2))
        .expect("the driver boundary update never waits for Activity");
    drop(held);
    assert_eq!(store.drain_updates().len(), 2);
}
