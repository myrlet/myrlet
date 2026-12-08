//! Human and `--json` rendering for `download`.

use std::io::{self, Write};

use serde::Serialize;

/// The compact receipt printed after a verified Artifact download.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadReceipt<'a> {
    pub task_id: &'a str,
    pub artifact_id: &'a str,
    pub output: &'a str,
    pub size_bytes: u64,
    pub sha256: &'a str,
}

/// Print the verified download receipt; Artifact bytes never reach `stdout`.
pub fn download_receipt<W: Write>(out: &mut W, receipt: &DownloadReceipt<'_>) -> io::Result<()> {
    writeln!(out, "Task: {}", receipt.task_id)?;
    writeln!(out, "Artifact: {}", receipt.artifact_id)?;
    writeln!(out, "Output: {}", super::sanitize_terminal(receipt.output))?;
    writeln!(out, "Bytes: {}", receipt.size_bytes)?;
    writeln!(out, "Sha256: {}", receipt.sha256)
}
