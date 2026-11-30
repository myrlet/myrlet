//! Incremental Activity capture from a Task's `events.jsonl`.
//!
//! The adapter captures the Harness's stdout into the Task directory, so a Worker crash
//! never breaks the Harness. This tailer reads only complete new lines past the **persisted**
//! byte offset and turns them into an ordered Activity timeline: `seq` is assigned in order
//! of first appearance (`seq 0`, the startup prompt, is owned by the runtime), then
//! `message` and `toolCall` items. A `toolCall` is upserted by `seq` (`running` at start,
//! replaced at end), and any call still unpaired when handling ends becomes `unknown`.
//!
//! The tailer keeps parser state and never re-uploads: the offset only advances once the Hub
//! accepts a batch, so a failed upload is retried from the same place.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use myrlet_protocol::activity::{ActivityItem, ActivityKind, ActivityStatus};

use super::{Activity, ActivityParser, RunFacts, ToolStatus};
use crate::HarnessKind;

/// One poll's worth of newly observed Activity plus the state to persist after upload.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ActivityBatch {
    /// Items to upsert by `(taskId, seq)`.
    pub items: Vec<ActivityItem>,
    /// The latest Summary text observed (once handling ends).
    pub summary: Option<String>,
    /// Highest `seq` this batch teaches the Hub about.
    pub last_seq: Option<u64>,
    /// Byte offset to persist once the Hub accepts the batch.
    pub offset: u64,
    /// Next `seq` to assign.
    pub next_seq: u64,
    /// Whether handling ended and the Summary / unpaired calls were finalized.
    pub ended: bool,
}

impl ActivityBatch {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.summary.is_none()
    }
}

/// Durable Activity checkpoint for one Task, persisted in `task.json` after every accepted
/// upload.
///
/// The byte offset alone is not enough to resume: sequence numbers must never be reused (the
/// Hub upserts by `(taskId, seq)`), a tool call whose start was acknowledged still needs its
/// later completion paired to the same seq, and the run facts already uploaded must not be
/// lost when the file prefix is never re-read. All three are therefore checkpointed here.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivityCheckpoint {
    /// Bytes of `events.jsonl` the Hub has accepted.
    pub offset: u64,
    /// The next free sequence number (monotonic; never reused).
    pub next_seq: u64,
    /// Tool calls started but not yet completed: `key`, `seq`, `name`, `input`.
    pub pending: Vec<PendingToolCall>,
    /// Run facts observed so far (model, session, usage).
    pub facts: RunFacts,
}

/// One started-but-unpaired tool call, so a completion after a restart lands on its seq.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingToolCall {
    pub key: String,
    pub seq: u64,
    pub name: String,
    pub input: Option<String>,
}

impl ActivityCheckpoint {
    /// The checkpoint of a Task that has not uploaded anything yet.
    pub fn fresh() -> Self {
        Self {
            offset: 0,
            next_seq: 1,
            pending: Vec::new(),
            facts: RunFacts::default(),
        }
    }
}

/// Stateful tailer for one Task's `events.jsonl`, seeded from `task.json` so a restarted
/// Worker resumes exactly where the Hub left off.
pub struct ActivityTailer {
    parser: ActivityParser,
    /// `key` → `(seq, name, input)` for tool calls started but not yet paired.
    pending: HashMap<String, (u64, String, Option<String>)>,
    offset: u64,
    next_seq: u64,
    finalized: bool,
}

impl ActivityTailer {
    pub fn new(kind: HarnessKind, checkpoint: ActivityCheckpoint) -> Self {
        Self {
            parser: ActivityParser::with_facts(kind, checkpoint.facts),
            pending: checkpoint
                .pending
                .into_iter()
                .map(|call| (call.key, (call.seq, call.name, call.input)))
                .collect(),
            offset: checkpoint.offset,
            next_seq: checkpoint.next_seq.max(1),
            finalized: false,
        }
    }

    /// The durable checkpoint of everything the Hub has accepted so far.
    pub fn checkpoint(&self) -> ActivityCheckpoint {
        ActivityCheckpoint {
            offset: self.offset,
            next_seq: self.next_seq,
            pending: self
                .pending
                .iter()
                .map(|(key, (seq, name, input))| PendingToolCall {
                    key: key.clone(),
                    seq: *seq,
                    name: name.clone(),
                    input: input.clone(),
                })
                .collect(),
            facts: self.parser.facts().clone(),
        }
    }

    /// Fold lines the Hub already accepted into the parser without emitting them, so the
    /// checkpoint works for a stream that was partially uploaded before this process started.
    /// Re-reading them rebuilds the parser's incremental state (e.g. Claude usage totals)
    /// without ever re-uploading: the checkpoint keeps their sequence numbers.
    pub fn absorb_accepted(&mut self, events_path: &Path) {
        if self.offset == 0 {
            return;
        }
        // Only the acknowledged prefix is read, never the whole file: `events.jsonl` grows
        // for the Harness's entire run and recovery runs at startup.
        let mut bytes = Vec::new();
        match std::fs::File::open(events_path)
            .and_then(|file| file.take(self.offset).read_to_end(&mut bytes))
        {
            Ok(read) => {
                if (read as u64) < self.offset {
                    tracing::warn!(
                        path = %events_path.display(),
                        accepted = self.offset,
                        read,
                        "events.jsonl is shorter than the accepted offset; parser state is partial"
                    );
                }
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    path = %events_path.display(),
                    accepted = self.offset,
                    "accepted prefix could not be re-read; continuing without the parser state \
                     it would rebuild (cumulative usage and earlier tool pairing may be lost)"
                );
                return;
            }
        }
        let complete = bytes
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |i| i + 1);
        for line in String::from_utf8_lossy(&bytes[..complete]).lines() {
            let _ = self.parser.push_line(line);
        }
    }

    /// Run-time facts observed so far (model, session, usage).
    pub fn facts(&self) -> &RunFacts {
        self.parser.facts()
    }

    /// The byte offset of complete lines handed to the parser so far. Persist it only once
    /// an upload is accepted, so unacknowledged lines are re-parsed after a restart.
    pub fn offset(&self) -> u64 {
        self.offset
    }

    /// Read every complete new line past the offset. The trailing partial line (no newline
    /// yet) is left for the next poll. Returns only items, Summary, and the *candidate*
    /// offset/next-seq; the caller persists the offset when uploading them.
    pub fn poll(&mut self, events_path: &Path) -> ActivityBatch {
        let mut batch = ActivityBatch::default();
        if let Some(text) = read_new_lines(events_path, &mut self.offset) {
            for line in text.lines() {
                let activities = self.parser.push_line(line);
                self.absorb(activities, &mut batch);
            }
        }
        self.fill_state(batch)
    }

    /// Finish the stream: emit the Summary that is only known once it ended, mark unpaired
    /// tool calls `unknown`, and freeze the tailer. Idempotent.
    pub fn finish(&mut self, events_path: &Path) -> ActivityBatch {
        let mut batch = self.poll(events_path);
        if self.finalized {
            return batch;
        }
        self.finalized = true;
        let tail = self.parser.finish();
        self.absorb(tail, &mut batch);
        let pending: Vec<_> = self.pending.drain().map(|(_, value)| value).collect();
        for (seq, name, input) in pending {
            batch.items.push(tool_item(
                seq,
                name,
                input,
                None,
                None,
                ActivityStatus::Unknown,
            ));
            batch.last_seq = Some(batch.last_seq.map_or(seq, |stored| stored.max(seq)));
        }
        batch.ended = true;
        self.fill_state(batch)
    }

    fn absorb(&mut self, activities: Vec<Activity>, batch: &mut ActivityBatch) {
        for activity in activities {
            match activity {
                Activity::Summary { text } => batch.summary = Some(text),
                Activity::Message { text } => {
                    let seq = self.take_seq();
                    batch.items.push(ActivityItem {
                        seq,
                        kind: ActivityKind::Message,
                        text: Some(text),
                        name: None,
                        input: None,
                        output: None,
                        is_error: None,
                        status: None,
                    });
                    batch.last_seq = Some(batch.last_seq.map_or(seq, |stored| stored.max(seq)));
                }
                Activity::ToolCall(call) => {
                    let input = tool_input(&call.input);
                    let status = match call.status {
                        ToolStatus::Running => ActivityStatus::Running,
                        ToolStatus::Completed => ActivityStatus::Completed,
                    };
                    let seq = match self.pending.remove(&call.key) {
                        Some((seq, _, _)) => seq,
                        None => {
                            let seq = self.take_seq();
                            if call.status == ToolStatus::Running {
                                self.pending
                                    .insert(call.key, (seq, call.name.clone(), input.clone()));
                            }
                            seq
                        }
                    };
                    batch.items.push(tool_item(
                        seq,
                        call.name,
                        input,
                        call.output,
                        call.is_error,
                        status,
                    ));
                    batch.last_seq = Some(batch.last_seq.map_or(seq, |stored| stored.max(seq)));
                }
            }
        }
    }

    fn fill_state(&self, mut batch: ActivityBatch) -> ActivityBatch {
        batch.offset = self.offset;
        batch.next_seq = self.next_seq;
        batch
    }

    fn take_seq(&mut self) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        seq
    }
}

fn tool_item(
    seq: u64,
    name: String,
    input: Option<String>,
    output: Option<String>,
    is_error: Option<bool>,
    status: ActivityStatus,
) -> ActivityItem {
    ActivityItem {
        seq,
        kind: ActivityKind::ToolCall,
        text: None,
        name: Some(name),
        input,
        output,
        is_error,
        status: Some(status),
    }
}

/// Serialize a tool input value for the wire; a JSON `null` stays absent.
fn tool_input(value: &serde_json::Value) -> Option<String> {
    (!value.is_null()).then(|| value.to_string())
}

/// Read from `offset` to EOF, advancing `offset` past the last complete line. A trailing
/// partial line is left for the next poll. `None` when the file is absent or unchanged.
fn read_new_lines(path: &Path, offset: &mut u64) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    file.seek(SeekFrom::Start(*offset)).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let newline = bytes.iter().rposition(|byte| *byte == b'\n')?;
    let complete = &bytes[..=newline];
    *offset += complete.len() as u64;
    Some(String::from_utf8_lossy(complete).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use myrlet_protocol::activity::ActivityUploadRequest;
    use serde_json::json;

    fn append(path: &Path, value: &serde_json::Value) {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        writeln!(file, "{value}").unwrap();
    }

    #[test]
    fn tool_calls_upsert_by_seq_and_unpaired_become_unknown() {
        let temp = tempfile::tempdir().unwrap();
        let events = temp.path().join("events.jsonl");
        let mut tailer = ActivityTailer::new(HarnessKind::Claude, ActivityCheckpoint::fresh());
        append(
            &events,
            &json!({"type":"assistant","message":{"content":[
                {"type":"text","text":"looking"},
                {"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"a"}}
            ]},"parent_tool_use_id":null}),
        );
        let first = tailer.poll(&events);
        assert_eq!(first.items.len(), 2);
        assert_eq!(first.items[0].seq, 1);
        assert_eq!(first.items[0].kind, ActivityKind::Message);
        assert_eq!(first.items[1].seq, 2);
        assert_eq!(first.items[1].status, Some(ActivityStatus::Running));

        append(
            &events,
            &json!({"type":"user","message":{"content":[
                {"type":"tool_result","tool_use_id":"t1","content":"body","is_error":false}
            ]},"parent_tool_use_id":null}),
        );
        let second = tailer.poll(&events);
        assert_eq!(second.items.len(), 1);
        assert_eq!(second.items[0].seq, 2, "the end replaces the running row");
        assert_eq!(second.items[0].status, Some(ActivityStatus::Completed));
        assert_eq!(second.items[0].output.as_deref(), Some("body"));

        let third = tailer.finish(&events);
        assert!(third.items.is_empty(), "nothing is left unpaired");
        assert!(third.ended);
    }

    #[test]
    fn an_unpaired_call_is_uploaded_once_as_unknown_when_handling_ends() {
        let temp = tempfile::tempdir().unwrap();
        let events = temp.path().join("events.jsonl");
        let mut tailer = ActivityTailer::new(HarnessKind::Claude, ActivityCheckpoint::fresh());
        append(
            &events,
            &json!({"type":"assistant","message":{"content":[
                {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"sleep"}}
            ]},"parent_tool_use_id":null}),
        );
        assert_eq!(tailer.poll(&events).items.len(), 1);
        let end = tailer.finish(&events);
        assert_eq!(end.items.len(), 1);
        assert_eq!(end.items[0].seq, 1, "the same seq is upserted");
        assert_eq!(end.items[0].status, Some(ActivityStatus::Unknown));
        assert!(
            tailer.finish(&events).items.is_empty(),
            "finish is idempotent"
        );
    }

    #[test]
    fn partial_lines_are_deferred_and_a_persisted_offset_resumes() {
        let temp = tempfile::tempdir().unwrap();
        let events = temp.path().join("events.jsonl");
        std::fs::write(
            &events,
            "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"one\"}]},\"parent_tool_use_id\":null}\n{\"type\":\"assis",
        )
        .unwrap();
        let mut tailer = ActivityTailer::new(HarnessKind::Claude, ActivityCheckpoint::fresh());
        let batch = tailer.poll(&events);
        assert_eq!(batch.items.len(), 1);
        assert_eq!(batch.items[0].text.as_deref(), Some("one"));
        let offset = batch.offset;

        std::fs::write(
            &events,
            "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"one\"}]},\"parent_tool_use_id\":null}\n{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"two\"}]},\"parent_tool_use_id\":null}\n",
        )
        .unwrap();
        // The durable checkpoint after the first accepted upload: offset and next seq.
        let checkpoint = ActivityCheckpoint {
            offset,
            next_seq: 2,
            ..ActivityCheckpoint::fresh()
        };
        let mut resumed = ActivityTailer::new(HarnessKind::Claude, checkpoint);
        let next = resumed.poll(&events);
        assert_eq!(next.items.len(), 1);
        assert_eq!(next.items[0].seq, 2);
        assert_eq!(next.items[0].text.as_deref(), Some("two"));

        let upload = ActivityUploadRequest {
            run: None,
            items: next.items,
            harness_summary: next.summary,
        };
        assert!(serde_json::to_value(upload).unwrap()["items"].is_array());
    }
}

#[cfg(test)]
mod absorb_tests {
    use super::*;
    use serde_json::json;

    fn line(text: &str) -> String {
        format!(
            "{}\n",
            json!({
                "type": "assistant",
                "message": { "content": [{ "type": "text", "text": text }] },
                "parent_tool_use_id": null,
            })
        )
    }

    #[test]
    fn absorb_reads_only_the_accepted_prefix() {
        let temp = tempfile::tempdir().unwrap();
        let events = temp.path().join("events.jsonl");
        let accepted = line("accepted");
        // The file already holds much more than what the Hub accepted.
        std::fs::write(&events, format!("{accepted}{}", line("unaccepted"))).unwrap();
        let checkpoint = ActivityCheckpoint {
            offset: accepted.len() as u64,
            ..ActivityCheckpoint::fresh()
        };
        let mut tailer = ActivityTailer::new(HarnessKind::Claude, checkpoint);
        tailer.absorb_accepted(&events);
        // The accepted line rebuilt parser state without being emitted; the unaccepted line
        // past the offset is still the tailer's to parse.
        assert_eq!(tailer.offset(), accepted.len() as u64);
        assert_eq!(tailer.facts(), &RunFacts::default());
        let next = tailer.poll(&events);
        assert_eq!(next.items.len(), 1);
        assert_eq!(next.items[0].text.as_deref(), Some("unaccepted"));
        assert_eq!(next.items[0].seq, 1);
    }

    #[test]
    fn absorb_survives_a_truncated_file_and_warns() {
        let temp = tempfile::tempdir().unwrap();
        let events = temp.path().join("events.jsonl");
        // The accepted offset points past the file (e.g. truncated or replaced).
        std::fs::write(&events, line("only")).unwrap();
        let checkpoint = ActivityCheckpoint {
            offset: 4096,
            ..ActivityCheckpoint::fresh()
        };
        let mut tailer = ActivityTailer::new(HarnessKind::Claude, checkpoint);
        tailer.absorb_accepted(&events);
        // Recovery must not panic or invent state; the tailer is still usable.
        assert_eq!(tailer.offset(), 4096);
        let next = tailer.poll(&events);
        assert!(next.items.is_empty(), "nothing new past a vanished prefix");
    }

    #[test]
    fn absorb_is_a_no_op_for_a_fresh_checkpoint() {
        let temp = tempfile::tempdir().unwrap();
        let events = temp.path().join("events.jsonl");
        std::fs::write(&events, line("one")).unwrap();
        let mut tailer = ActivityTailer::new(HarnessKind::Claude, ActivityCheckpoint::fresh());
        tailer.absorb_accepted(&events);
        let next = tailer.poll(&events);
        assert_eq!(next.items.len(), 1);
        assert_eq!(next.items[0].text.as_deref(), Some("one"));
    }
}
