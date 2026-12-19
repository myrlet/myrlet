//! Human and `--json` rendering for `restore`.

use std::io::{self, Write};

use serde::Serialize;

/// The compact receipt printed after a verified restore.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreReceipt<'a> {
    pub input: &'a str,
    pub target: &'a str,
    pub files: u32,
    pub bytes: u64,
}

/// Print the restore receipt.
pub fn restore_receipt<W: Write>(out: &mut W, receipt: &RestoreReceipt<'_>) -> io::Result<()> {
    writeln!(
        out,
        "Restored: {}",
        super::sanitize_terminal(receipt.target)
    )?;
    writeln!(
        out,
        "  Input:       {}",
        super::sanitize_terminal(receipt.input)
    )?;
    writeln!(out, "  Files:       {}", receipt.files)?;
    writeln!(out, "  Bytes:       {}", receipt.bytes)
}
