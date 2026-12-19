//! `restore --local --input <backup.tar.gz> --target <hub-dir>`: restore a stopped Hub.
//!
//! This is an offline Hub-local Root operation: it never contacts the Hub or its admin
//! socket, and accepts only the OS administrator effective UID. All archive verification
//! and database checks run before the target directory is replaced.

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::output::{self, RestoreReceipt};
use crate::CliError;

/// Verify and restore one backup archive as the offline OS administrator.
pub(super) async fn execute<W: Write>(
    input: String,
    target: String,
    force: bool,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    require_os_administrator()?;
    let input = absolute_path(&input, "input")?;
    let target = absolute_path(&target, "target")?;
    let summary =
        tokio::task::spawn_blocking(move || store::restore::restore_backup(&input, &target, force))
            .await
            .map_err(|error| CliError::Runtime(format!("restore task failed: {error}")))?
            .map_err(|error| CliError::Runtime(error.to_string()))?;
    let receipt = RestoreReceipt {
        input: &summary.input,
        target: &summary.target,
        files: summary.files,
        bytes: summary.bytes,
    };
    super::render(stdout, &receipt, json, |out| {
        output::restore_receipt(out, &receipt)
    })
}

fn absolute_path(raw: &str, label: &str) -> Result<PathBuf, CliError> {
    let path = Path::new(raw);
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    let cwd = std::env::current_dir().map_err(|error| {
        CliError::Runtime(format!("cannot resolve {label} path {raw}: {error}"))
    })?;
    Ok(cwd.join(path))
}

#[cfg(unix)]
fn require_os_administrator() -> Result<(), CliError> {
    // SAFETY: geteuid takes no arguments and only reads the current process credential.
    if unsafe { libc::geteuid() } == 0 {
        Ok(())
    } else {
        Err(CliError::Runtime(
            "restore is an offline Hub-local Root operation and must run as the OS \
             administrator (UID 0), for example with `sudo`"
                .to_string(),
        ))
    }
}

#[cfg(not(unix))]
fn require_os_administrator() -> Result<(), CliError> {
    Err(CliError::Runtime(
        "restore requires a Unix-like host with an OS administrator identity".to_string(),
    ))
}
