//! Follow the Harness's own stdout file (`events.jsonl`) for native protocol records.
//!
//! The Worker never reads the child's stdout through a pipe: the child writes straight into
//! the file, so the raw archive survives a Worker crash. The driver reads complete LF-framed
//! records appended after the execution started; it never writes to the file.
//!
//! Every delivered [record](Record) carries its exact byte interval in `events.jsonl`, so a
//! Round boundary is pinned to observed bytes rather than to a re-serialized JSON size. The
//! interval counts every source byte, including a CR before the LF and the LF itself; an
//! oversized frame that is skipped still advances the interval so later records stay exact.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt};
use tokio::sync::mpsc;

/// Initial and maximum idle re-read delays.
const POLL_MIN: Duration = Duration::from_millis(20);
const POLL_MAX: Duration = Duration::from_secs(1);
/// Records longer than this are skipped (no control record approaches it).
pub const MAX_RECORD_BYTES: usize = 32 * 1024 * 1024;
/// Records buffered between the follower and the driver.
const CHANNEL: usize = 256;
/// Drain after this much queued allocation. One final record can cross the window.
const WINDOW_BYTES: usize = 4 * 1024 * 1024;

/// One observed byte interval of `events.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// First byte of the native record (inclusive).
    pub start: u64,
    /// First byte after the record's LF (exclusive), as written by the Harness.
    pub end: u64,
    /// The decoded record payload with its framing removed; `None` when an oversized frame
    /// was skipped. A skipped frame is still a real byte interval, never native evidence.
    pub bytes: Option<Vec<u8>>,
}

/// Start following `path` from byte `offset`; the task stops when the receiver is dropped.
pub fn follow(
    path: PathBuf,
    offset: u64,
    phase: tokio::sync::watch::Receiver<crate::adapter::runner::ExecutionPhase>,
) -> mpsc::Receiver<Record> {
    let (tx, rx) = mpsc::channel(CHANNEL);
    tokio::spawn(async move {
        if let Err(error) = run(&path, offset, &tx, phase).await {
            tracing::warn!(%error, path = %path.display(), "native stdout follower stopped");
        }
    });
    rx
}

#[derive(Debug)]
struct IdlePoll(Duration);

impl IdlePoll {
    fn new() -> Self {
        Self(POLL_MIN)
    }

    fn current(&self) -> Duration {
        self.0
    }

    fn advance(&mut self) {
        self.0 = self.0.saturating_mul(2).min(POLL_MAX);
    }

    fn reset(&mut self) {
        self.0 = POLL_MIN;
    }
}

fn phase_ended(
    phase: &tokio::sync::watch::Receiver<crate::adapter::runner::ExecutionPhase>,
) -> bool {
    matches!(
        *phase.borrow(),
        crate::adapter::runner::ExecutionPhase::Ended
            | crate::adapter::runner::ExecutionPhase::Unresolved
    )
}

async fn run(
    path: &Path,
    offset: u64,
    tx: &mpsc::Sender<Record>,
    phase: tokio::sync::watch::Receiver<crate::adapter::runner::ExecutionPhase>,
) -> std::io::Result<()> {
    let mut file = tokio::fs::File::from_std(crate::private_file::open_private_readonly(path)?);
    file.seek(std::io::SeekFrom::Start(offset)).await?;
    follow_reader(&mut file, offset, tx, phase).await
}

async fn follow_reader<R: AsyncRead + Unpin>(
    reader: &mut R,
    offset: u64,
    tx: &mpsc::Sender<Record>,
    mut phase: tokio::sync::watch::Receiver<crate::adapter::runner::ExecutionPhase>,
) -> std::io::Result<()> {
    let mut framer = Framer::new(offset);
    let mut chunk = vec![0_u8; 64 * 1024];
    let mut window = 0;
    let mut idle_poll = IdlePoll::new();
    let mut phase_closed = false;
    while !tx.is_closed() {
        let ended_before_read = phase_closed || phase_ended(&phase);
        let read = reader.read(&mut chunk).await?;
        if read == 0 {
            if ended_before_read {
                return Ok(());
            }
            if phase_closed || phase_ended(&phase) {
                continue;
            }
            tokio::select! {
                () = tokio::time::sleep(idle_poll.current()) => idle_poll.advance(),
                () = tx.closed() => return Ok(()),
                changed = phase.changed() => {
                    if changed.is_err() {
                        phase_closed = true;
                    }
                }
            }
            continue;
        }
        idle_poll.reset();
        for mut record in framer.push(&chunk[..read]) {
            if tx.capacity() == CHANNEL {
                window = 0;
            }
            if let Some(bytes) = &mut record.bytes {
                // Vec growth (including a stripped CR) can exceed the payload limit.
                if bytes.capacity() > MAX_RECORD_BYTES {
                    bytes.shrink_to_fit();
                }
                window += bytes.capacity();
            }
            if tx.send(record).await.is_err() {
                return Ok(());
            }
            if window >= WINDOW_BYTES {
                // As the sole sender we can wait for an empty queue without
                // polling. Dropping the reservation returns all slots at once.
                let Ok(slots) = tx.reserve_many(CHANNEL).await else {
                    return Ok(());
                };
                drop(slots);
                window = 0;
            }
        }
    }
    Ok(())
}

/// Strict LF framing (an optional CR before LF is stripped from the payload only); never
/// splits on Unicode separators, which are valid inside JSON strings.
///
/// The framer tracks the absolute byte position within the file, starting from the offset it
/// was created with, so each record's interval is exact even across chunk boundaries.
#[derive(Debug)]
pub struct Framer {
    pending: Vec<u8>,
    discarding: bool,
    /// Absolute file position of the next byte to arrive.
    position: u64,
    /// Absolute start of the record currently being assembled.
    record_start: u64,
    /// A record is being assembled (its first byte has been seen).
    in_record: bool,
}

impl Default for Framer {
    fn default() -> Self {
        Self::new(0)
    }
}

impl Framer {
    pub fn new(offset: u64) -> Self {
        Self {
            pending: Vec::new(),
            discarding: false,
            position: offset,
            record_start: offset,
            in_record: false,
        }
    }

    pub fn push(&mut self, bytes: &[u8]) -> Vec<Record> {
        let mut records = Vec::new();
        for piece in bytes.split_inclusive(|byte| *byte == b'\n') {
            if !self.in_record {
                self.record_start = self.position;
                self.in_record = true;
            }
            // Count the payload independently of chunking. A trailing CR may still
            // become framing when LF arrives in the next read.
            let payload = piece.strip_suffix(b"\n").unwrap_or(piece);
            let complete = payload.len() != piece.len();
            if !self.discarding {
                let length = self.pending.len() + payload.len();
                let last = payload.last().or_else(|| self.pending.last());
                let limit = MAX_RECORD_BYTES + usize::from(last == Some(&b'\r'));
                if length > limit {
                    tracing::warn!("skipping an oversized native stdout record");
                    self.pending = Vec::new();
                    self.discarding = true;
                } else {
                    self.pending.extend_from_slice(payload);
                }
            }
            self.position += piece.len() as u64;
            if complete {
                let start = self.record_start;
                let end = self.position;
                self.in_record = false;
                if self.discarding {
                    self.discarding = false;
                    records.push(Record {
                        start,
                        end,
                        bytes: None,
                    });
                } else {
                    let mut record = std::mem::take(&mut self.pending);
                    if record.last() == Some(&b'\r') {
                        record.pop();
                    }
                    records.push(Record {
                        start,
                        end,
                        bytes: Some(record),
                    });
                }
            }
        }
        records
    }
}

#[cfg(test)]
mod tests {
    use super::{Framer, Record};

    fn private_tempdir() -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        directory
    }

    #[test]
    fn idle_poll_backoff_is_bounded_and_resets_after_activity() {
        let mut poll = super::IdlePoll::new();
        for milliseconds in [20, 40, 80, 160, 320, 640, 1_000, 1_000] {
            assert_eq!(
                poll.current(),
                std::time::Duration::from_millis(milliseconds)
            );
            poll.advance();
        }
        poll.reset();
        assert_eq!(poll.current(), super::POLL_MIN);
    }

    async fn assert_trailing_record_survives_idle_backoff(drop_phase_sender: bool) {
        use crate::adapter::runner::ExecutionPhase;
        use std::io::Write;
        use std::time::Duration;
        use tokio::sync::watch;

        let directory = private_tempdir();
        let path = directory.path().join("events.jsonl");
        protocol::write_private_file_atomic(&path, b"").unwrap();
        let (phase_tx, phase) = watch::channel(ExecutionPhase::Running);
        let mut records = super::follow(path.clone(), 0, phase);

        // Let the follower observe EOF and enter its bounded idle wait before the
        // trailing record and terminal phase transition arrive.
        tokio::time::sleep(Duration::from_millis(200)).await;

        let final_record = br#"{"id":1,"result":null}"#;
        {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .expect("append events");
            file.write_all(final_record).expect("write final record");
            file.write_all(b"\n").expect("write record newline");
        }
        if drop_phase_sender {
            drop(phase_tx);
        } else {
            phase_tx.send_replace(ExecutionPhase::Ended);
        }

        let record = tokio::time::timeout(Duration::from_secs(2), records.recv())
            .await
            .expect("the follower reads after the phase transition")
            .expect("the follower still delivers the trailing record");
        assert_eq!(record.bytes.as_deref(), Some(&final_record[..]));
        assert_eq!(
            (record.start, record.end),
            (0, final_record.len() as u64 + 1)
        );
        assert!(
            tokio::time::timeout(Duration::from_secs(2), records.recv())
                .await
                .expect("the follower closes after draining EOF")
                .is_none(),
            "the follower exits only after its final EOF read"
        );
    }

    #[tokio::test]
    async fn phase_end_does_not_drop_a_trailing_record_after_idle_backoff() {
        assert_trailing_record_survives_idle_backoff(false).await;
    }

    #[tokio::test]
    async fn dropped_phase_sender_does_not_drop_a_trailing_record_after_idle_backoff() {
        assert_trailing_record_survives_idle_backoff(true).await;
    }

    struct InFlightRecordReader {
        record: Vec<u8>,
        pending: Option<Vec<u8>>,
        transition: Option<ScriptedTransition>,
        phase: Option<tokio::sync::watch::Sender<crate::adapter::runner::ExecutionPhase>>,
    }

    enum ScriptedTransition {
        PhaseEnded,
        SenderDropped,
    }

    impl tokio::io::AsyncRead for InFlightRecordReader {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            use crate::adapter::runner::ExecutionPhase;

            if let Some(bytes) = self.pending.take() {
                buf.put_slice(&bytes);
                return std::task::Poll::Ready(Ok(()));
            }
            if let Some(transition) = self.transition.take() {
                self.pending = Some(self.record.clone());
                match transition {
                    ScriptedTransition::PhaseEnded => {
                        self.phase
                            .as_ref()
                            .expect("phase sender")
                            .send_replace(ExecutionPhase::Ended);
                    }
                    ScriptedTransition::SenderDropped => {
                        self.phase.take();
                    }
                }
                return std::task::Poll::Ready(Ok(()));
            }
            std::task::Poll::Ready(Ok(()))
        }
    }

    async fn assert_in_flight_record_survives(transition: ScriptedTransition) {
        use crate::adapter::runner::ExecutionPhase;
        use tokio::sync::watch;

        let payload = br#"{"id":1,"result":null}"#;
        let mut record = payload.to_vec();
        record.push(b'\n');
        let (phase_tx, phase) = watch::channel(ExecutionPhase::Running);
        let mut reader = InFlightRecordReader {
            record,
            pending: None,
            transition: Some(transition),
            phase: Some(phase_tx),
        };
        let (tx, mut records) = tokio::sync::mpsc::channel(super::CHANNEL);

        super::follow_reader(&mut reader, 0, &tx, phase)
            .await
            .expect("scripted follower");
        drop(tx);

        let record = records
            .recv()
            .await
            .expect("the record written during the in-flight read is delivered");
        assert_eq!(record.bytes.as_deref(), Some(&payload[..]));
        assert_eq!((record.start, record.end), (0, payload.len() as u64 + 1));
        assert!(records.recv().await.is_none());
    }

    #[tokio::test]
    async fn record_written_during_in_flight_eof_survives_phase_end() {
        assert_in_flight_record_survives(ScriptedTransition::PhaseEnded).await;
    }

    #[tokio::test]
    async fn record_written_during_in_flight_eof_survives_sender_drop() {
        assert_in_flight_record_survives(ScriptedTransition::SenderDropped).await;
    }

    #[tokio::test]
    async fn abrupt_eof_preserves_complete_bytes_and_drops_an_unframed_tail() {
        use crate::adapter::runner::ExecutionPhase;
        use tokio::sync::{mpsc, watch};

        let complete = br#"{"id":1,"result":null}"#;
        let malformed = b"{\"value\":\"\xff\"}";
        let partial = br#"{"id":2"#;
        let mut stream = complete.to_vec();
        stream.push(b'\n');
        stream.extend_from_slice(malformed);
        stream.push(b'\n');
        stream.extend_from_slice(partial);

        let (_, phase) = watch::channel(ExecutionPhase::Ended);
        let (tx, mut records) = mpsc::channel(super::CHANNEL);
        let mut reader: &[u8] = &stream;
        super::follow_reader(&mut reader, 0, &tx, phase)
            .await
            .expect("scripted follower");
        drop(tx);

        let first = records.recv().await.expect("complete JSON record");
        assert_eq!(first.bytes.as_deref(), Some(complete.as_slice()));
        assert_eq!((first.start, first.end), (0, complete.len() as u64 + 1));
        let second = records.recv().await.expect("malformed UTF-8 record");
        assert_eq!(second.bytes.as_deref(), Some(malformed.as_slice()));
        assert_eq!(
            (second.start, second.end),
            (
                complete.len() as u64 + 1,
                complete.len() as u64 + malformed.len() as u64 + 2,
            )
        );
        assert!(
            records.recv().await.is_none(),
            "a final line without LF is unframed and must not be delivered"
        );
    }

    #[cfg(target_os = "linux")]
    fn open_descriptors_for(path: &std::path::Path) -> usize {
        let expected = std::fs::canonicalize(path).expect("canonical events path");
        std::fs::read_dir("/proc/self/fd")
            .expect("read process descriptors")
            .filter_map(Result::ok)
            .filter_map(|entry| std::fs::read_link(entry.path()).ok())
            .filter(|target| {
                std::fs::canonicalize(target)
                    .ok()
                    .is_some_and(|resolved| resolved == expected)
            })
            .count()
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn dropping_receiver_releases_the_follower_file_descriptor() {
        use crate::adapter::runner::ExecutionPhase;
        use std::time::{Duration, Instant};
        use tokio::sync::watch;

        let directory = private_tempdir();
        let path = directory.path().join("events.jsonl");
        protocol::write_private_file_atomic(&path, b"").unwrap();
        let (_phase, phase) = watch::channel(ExecutionPhase::Running);
        let receiver = super::follow(path.clone(), 0, phase);

        let opened = Instant::now() + Duration::from_secs(2);
        while open_descriptors_for(&path) == 0 {
            assert!(
                Instant::now() < opened,
                "the follower never opened its input file"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        drop(receiver);
        let released = Instant::now() + Duration::from_secs(2);
        while open_descriptors_for(&path) != 0 {
            assert!(
                Instant::now() < released,
                "the stopped follower retained its input file descriptor"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn stalled_driver_bounds_queue_then_drains_in_order_and_releases_follower() {
        use super::{CHANNEL, MAX_RECORD_BYTES, WINDOW_BYTES};
        use crate::adapter::runner::ExecutionPhase;
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        use tokio::sync::{mpsc, watch};

        let directory = private_tempdir();
        let path = directory.path().join("events.jsonl");
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        let reply = br#"{"id":1,"result":null}"#;
        let small = WINDOW_BYTES / 4;
        file.write_all(b"old\n").unwrap();
        for size in [small, MAX_RECORD_BYTES] {
            file.write_all(&vec![b'x'; size]).unwrap();
            file.write_all(b"\r\n").unwrap();
        }
        file.write_all(reply).unwrap();
        file.write_all(b"\n").unwrap();
        file.write_all(&vec![b'y'; WINDOW_BYTES]).unwrap();
        file.write_all(b"\n").unwrap();
        drop(file);

        let (tx, mut rx) = mpsc::channel(CHANNEL);
        let (_, phase) = watch::channel(ExecutionPhase::Running);
        let follower = tokio::spawn(async move { super::run(&path, 4, &tx, phase).await });
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            // A pending full-channel reservation takes the remaining free slots.
            while rx.capacity() != 0 {
                tokio::task::yield_now().await;
            }
            assert_eq!(rx.len(), 2);
            let mut start = 4;
            let mut queued = 0;
            for size in [small, MAX_RECORD_BYTES] {
                let record = rx.recv().await.unwrap();
                let end = start + size as u64 + 2;
                assert_eq!((record.start, record.end), (start, end));
                let bytes = record.bytes.unwrap();
                assert_eq!(bytes.len(), size);
                queued += bytes.capacity();
                start = end;
            }
            assert!(queued <= WINDOW_BYTES + MAX_RECORD_BYTES);
            let control = rx.recv().await.unwrap();
            assert_eq!(control.bytes.as_deref(), Some(reply.as_slice()));
            assert_eq!(
                (control.start, control.end),
                (start, start + reply.len() as u64 + 1)
            );
            while rx.capacity() != 0 {
                tokio::task::yield_now().await;
            }
            assert_eq!(rx.len(), 1);
            drop(rx);
            follower.await.unwrap().unwrap();
        })
        .await
        .expect("follower should resume and stop on receiver drop");
    }

    #[test]
    fn frames_split_only_on_lf_and_strip_cr() {
        let mut framer = Framer::default();
        assert!(framer.push(b"{\"a\":1").is_empty());
        let records = framer.push("}\r\n{\"t\":\"x\u{2028}y\"}\n{\"b\"".as_bytes());
        assert_eq!(
            records,
            vec![
                Record {
                    start: 0,
                    end: 9,
                    bytes: Some(b"{\"a\":1}".to_vec())
                },
                Record {
                    start: 9,
                    end: 9 + "{\"t\":\"x\u{2028}y\"}\n".len() as u64,
                    bytes: Some("{\"t\":\"x\u{2028}y\"}".as_bytes().to_vec())
                }
            ],
            "intervals count the exact source bytes, including the CRLF"
        );
        assert_eq!(
            framer.push(b":2}\n"),
            vec![Record {
                start: 9 + "{\"t\":\"x\u{2028}y\"}\n".len() as u64,
                end: 9 + "{\"t\":\"x\u{2028}y\"}\n{\"b\":2}\n".len() as u64,
                bytes: Some(b"{\"b\":2}".to_vec())
            }]
        );
    }

    #[test]
    fn offsets_continue_from_the_start_offset() {
        let mut framer = Framer::new(1_000);
        let records = framer.push(b"{\"x\":1}\r\n{\"y\":2}\n");
        assert_eq!(records[0].start, 1_000);
        assert_eq!(records[0].end, 1_009, "the CR and LF are counted");
        assert_eq!(records[1].start, 1_009);
        assert_eq!(records[1].end, 1_017);
    }

    #[test]
    fn an_oversized_frame_is_skipped_with_its_exact_interval() {
        let mut framer = Framer::new(0);
        let mut huge = vec![b'{'; super::MAX_RECORD_BYTES + 1];
        // No LF yet: the pending frame is dropped and the rest is discarded.
        assert!(framer.push(&huge).is_empty());
        huge.extend_from_slice(b"rest");
        assert!(framer.push(&huge).is_empty());
        let skipped = framer.push(b"\n{\"ok\":1}\n");
        assert_eq!(
            skipped,
            vec![
                Record {
                    start: 0,
                    end: 2 * (super::MAX_RECORD_BYTES as u64 + 1) + 4 + 1,
                    bytes: None,
                },
                Record {
                    start: 2 * (super::MAX_RECORD_BYTES as u64 + 1) + 4 + 1,
                    end: 2 * (super::MAX_RECORD_BYTES as u64 + 1) + 4 + 1 + 9,
                    bytes: Some(b"{\"ok\":1}".to_vec()),
                }
            ]
        );
    }

    #[test]
    fn a_partial_line_defers_and_keeps_its_start() {
        let mut framer = Framer::new(5);
        assert!(framer.push(b"ab").is_empty());
        let records = framer.push(b"cd\n");
        assert_eq!(
            records,
            vec![Record {
                start: 5,
                end: 10,
                bytes: Some(b"abcd".to_vec())
            }]
        );
    }
    #[test]
    fn oversized_complete_frame_is_skipped_even_when_the_last_chunk_contains_lf() {
        let mut framer = Framer::new(17);
        let payload = vec![b' '; super::MAX_RECORD_BYTES];
        assert!(framer.push(&payload).is_empty());
        let records = framer.push(b"{}\n{}\n");
        assert_eq!(records.len(), 2);
        assert!(records[0].bytes.is_none());
        let end = 17 + payload.len() as u64 + 3;
        assert_eq!((records[0].start, records[0].end), (17, end));
        assert_eq!(
            records[1],
            Record {
                start: end,
                end: end + 3,
                bytes: Some(b"{}".to_vec())
            }
        );
    }

    #[test]
    fn truncated_or_malformed_stream_never_consumes_a_later_rpc_reply() {
        use crate::harness::{codec::Decoded, HarnessKind};
        let mut codec = (HarnessKind::Codex.harness().codec)();
        let mut framer = Framer::new(5);
        let stream = b"{\"id\":1,\nnull\n[]\n\xff\n{\"id\":1,\"result\":null}\r\n{\"id\":2}";
        let mut replies = 0;
        for byte in stream {
            for record in framer.push(std::slice::from_ref(byte)) {
                let decoded = codec.decode(record.bytes.as_deref().unwrap());
                if !decoded.rpc.is_empty() {
                    assert_eq!(decoded.rpc, [(1, Ok(serde_json::Value::Null))]);
                    replies += 1;
                } else {
                    assert_eq!(decoded, Decoded::default());
                }
            }
        }
        assert_eq!(replies, 1);
        assert_eq!(framer.push(b"\n")[0].end, 6 + stream.len() as u64);
    }

    #[tokio::test]
    async fn symlinked_events_are_not_followed_to_a_sibling() {
        use crate::adapter::runner::ExecutionPhase;
        use std::os::unix::fs::symlink;
        use std::time::Duration;
        use tokio::sync::watch;

        let directory = private_tempdir();
        let sibling = directory.path().join("sibling.jsonl");
        let path = directory.path().join("events.jsonl");
        protocol::write_private_file_atomic(&sibling, b"{\"type\":\"secret\"}\n").unwrap();
        symlink(&sibling, &path).unwrap();
        let (_phase, phase) = watch::channel(ExecutionPhase::Running);
        let mut records = super::follow(path, 0, phase);

        assert!(tokio::time::timeout(Duration::from_secs(2), records.recv())
            .await
            .expect("the follower must not follow a symlink")
            .is_none());
    }

    #[tokio::test]
    async fn fifo_events_do_not_wedge_the_follower() {
        use crate::adapter::runner::ExecutionPhase;
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        use std::time::Duration;
        use tokio::sync::watch;

        let directory = private_tempdir();
        let path = directory.path().join("events.jsonl");
        let path_c = CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: `path_c` is a valid NUL-terminated path in a live temporary directory.
        assert_eq!(unsafe { libc::mkfifo(path_c.as_ptr(), 0o600) }, 0);
        let (_phase, phase) = watch::channel(ExecutionPhase::Running);
        let mut records = super::follow(path, 0, phase);

        assert!(tokio::time::timeout(Duration::from_secs(2), records.recv())
            .await
            .expect("the follower must reject a FIFO without blocking")
            .is_none());
    }
}
