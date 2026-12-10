//! Follow the Harness's own stdout file (`events.jsonl`) for native protocol records.
//!
//! The Worker never reads the child's stdout through a pipe: the child writes straight into
//! the file, so the raw archive survives a Worker crash. The driver reads complete LF-framed
//! records appended after the execution started; it never writes to the file.

use std::path::PathBuf;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::mpsc;

/// How often an idle file is re-read.
const POLL: Duration = Duration::from_millis(20);
/// Records longer than this are skipped (no control record approaches it).
pub const MAX_RECORD_BYTES: usize = 32 * 1024 * 1024;
/// Records buffered between the follower and the driver.
const CHANNEL: usize = 256;

/// Start following `path` from byte `offset`; the task stops when the receiver is dropped.
pub fn follow(path: PathBuf, offset: u64) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel(CHANNEL);
    tokio::spawn(async move {
        if let Err(error) = run(&path, offset, &tx).await {
            tracing::warn!(%error, path = %path.display(), "native stdout follower stopped");
        }
    });
    rx
}

async fn run(path: &PathBuf, offset: u64, tx: &mpsc::Sender<Vec<u8>>) -> std::io::Result<()> {
    let mut file = tokio::fs::File::open(path).await?;
    file.seek(std::io::SeekFrom::Start(offset)).await?;
    let mut framer = Framer::default();
    let mut chunk = vec![0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut chunk).await?;
        if read == 0 {
            if tx.is_closed() {
                return Ok(());
            }
            tokio::time::sleep(POLL).await;
            continue;
        }
        for record in framer.push(&chunk[..read]) {
            if tx.send(record).await.is_err() {
                return Ok(());
            }
        }
    }
}

/// Strict LF framing (an optional CR before LF is stripped); never splits on Unicode
/// separators, which are valid inside JSON strings.
#[derive(Debug, Default)]
pub struct Framer {
    pending: Vec<u8>,
    discarding: bool,
}

impl Framer {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut records = Vec::new();
        for piece in bytes.split_inclusive(|byte| *byte == b'\n') {
            let complete = piece.last() == Some(&b'\n');
            if !self.discarding {
                self.pending.extend_from_slice(piece);
                if self.pending.len() > MAX_RECORD_BYTES && !complete {
                    tracing::warn!("skipping an oversized native stdout record");
                    self.pending.clear();
                    self.discarding = true;
                }
            }
            if complete {
                if self.discarding {
                    self.discarding = false;
                } else {
                    let mut record = std::mem::take(&mut self.pending);
                    record.pop();
                    if record.last() == Some(&b'\r') {
                        record.pop();
                    }
                    records.push(record);
                }
            }
        }
        records
    }
}

#[cfg(test)]
mod tests {
    use super::Framer;

    #[test]
    fn frames_split_only_on_lf_and_strip_cr() {
        let mut framer = Framer::default();
        assert!(framer.push(b"{\"a\":1").is_empty());
        let records = framer.push("}\r\n{\"t\":\"x\u{2028}y\"}\n{\"b\"".as_bytes());
        assert_eq!(
            records,
            vec![
                b"{\"a\":1}".to_vec(),
                "{\"t\":\"x\u{2028}y\"}".as_bytes().to_vec()
            ]
        );
        assert_eq!(framer.push(b":2}\n"), vec![b"{\"b\":2}".to_vec()]);
    }
}
