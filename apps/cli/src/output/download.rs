//! Human and `--json` rendering for `download`.

use std::io::{self, Write};

use serde::Serialize;

/// The compact receipt printed after a verified Artifact or archive download.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadReceipt<'a> {
    pub task_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact_id: Option<&'a str>,
    #[serde(skip_serializing_if = "is_false")]
    pub archive: bool,
    pub output: &'a str,
    pub size_bytes: u64,
    pub sha256: &'a str,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Print the verified download receipt; downloaded bytes never reach `stdout`.
pub fn download_receipt<W: Write>(out: &mut W, receipt: &DownloadReceipt<'_>) -> io::Result<()> {
    writeln!(out, "Task: {}", receipt.task_id)?;
    if let Some(artifact_id) = receipt.artifact_id {
        writeln!(out, "Artifact: {artifact_id}")?;
    } else {
        writeln!(out, "Archive: raw stdout")?;
    }
    writeln!(out, "Output: {}", super::sanitize_terminal(receipt.output))?;
    writeln!(out, "Bytes: {}", receipt.size_bytes)?;
    writeln!(out, "Sha256: {}", receipt.sha256)
}
