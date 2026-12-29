//! Local-data size, WAL, and filesystem capacity thresholds.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Warn when `hub.sqlite-wal` grows beyond this size.
pub(crate) const SQLITE_WAL_WARN_BYTES: u64 = 64 * 1024 * 1024;
/// Warn when the filesystem holding `MYRLET_HOME` has less than this much free space.
pub(crate) const LOW_DISK_FREE_BYTES: u64 = 512 * 1024 * 1024;
/// Also warn when less than this percentage of the filesystem remains available.
pub(crate) const LOW_DISK_FREE_PERCENT: u64 = 5;

pub(crate) fn sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

pub(crate) fn directory_size(path: &Path) -> Result<Option<u64>, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("could not inspect {}: {error}", path.display())),
    };
    if metadata.file_type().is_symlink() {
        return Err(format!("refusing to traverse symlink {}", path.display()));
    }
    if metadata.is_file() {
        return Ok(Some(metadata.len()));
    }
    if !metadata.is_dir() {
        return Ok(Some(0));
    }

    let mut total = 0u64;
    let mut pending = vec![path.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound && dir == path => return Ok(None),
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("could not read {}: {error}", dir.display())),
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(format!("could not read {}: {error}", dir.display())),
            };
            total = total.saturating_add(child_size(entry.path(), &mut pending)?);
        }
    }
    Ok(Some(total))
}

pub(super) fn child_size(child: PathBuf, pending: &mut Vec<PathBuf>) -> Result<u64, String> {
    match fs::symlink_metadata(&child) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(format!("refusing to traverse symlink {}", child.display()))
        }
        Ok(metadata) if metadata.is_file() => Ok(metadata.len()),
        Ok(metadata) => {
            if metadata.is_dir() {
                pending.push(child);
            }
            Ok(0)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(0),
        Err(error) => Err(format!("could not inspect {}: {error}", child.display())),
    }
}

pub(crate) fn file_size_if_present(path: &Path) -> Result<Option<u64>, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(format!("refusing to inspect symlink {}", path.display()))
        }
        Ok(metadata) if metadata.is_file() => Ok(Some(metadata.len())),
        Ok(_) => Err(format!("{} is not a regular file", path.display())),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("could not inspect {}: {error}", path.display())),
    }
}

pub(crate) fn wal_exceeds_threshold(wal_bytes: u64) -> bool {
    wal_bytes > SQLITE_WAL_WARN_BYTES
}

pub(crate) fn disk_is_critically_low(free_bytes: Option<u64>, total_bytes: Option<u64>) -> bool {
    let Some(free_bytes) = free_bytes else {
        return false;
    };
    if free_bytes < LOW_DISK_FREE_BYTES {
        return true;
    }
    total_bytes.is_some_and(|total_bytes| {
        total_bytes > 0
            && free_bytes.saturating_mul(100) < total_bytes.saturating_mul(LOW_DISK_FREE_PERCENT)
    })
}

pub(crate) fn format_bytes(bytes: u64) -> String {
    const UNITS: [(&str, u64); 4] = [
        ("TiB", 1 << 40),
        ("GiB", 1 << 30),
        ("MiB", 1 << 20),
        ("KiB", 1 << 10),
    ];
    for (unit, size) in UNITS {
        if bytes >= size {
            let value = bytes as f64 / size as f64;
            return if value >= 10.0 {
                format!("{value:.0} {unit}")
            } else {
                format!("{value:.1} {unit}")
            };
        }
    }
    format!("{bytes} B")
}

#[cfg(target_os = "linux")]
pub(crate) fn disk_capacity(path: &Path) -> (Option<u64>, Option<u64>) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return (None, None);
    };
    // SAFETY: `statvfs` initializes the structure on success; the pointer is valid for the call.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `path` is NUL-terminated and `stat` is valid for writes during the call.
    if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
        return (None, None);
    }
    let block_size = stat.f_frsize as u64;
    (
        (stat.f_blocks as u64).checked_mul(block_size),
        (stat.f_bavail as u64).checked_mul(block_size),
    )
}

#[cfg(target_os = "macos")]
pub(crate) fn disk_capacity(path: &Path) -> (Option<u64>, Option<u64>) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return (None, None);
    };
    // SAFETY: the struct holds only integers and byte arrays, so all-zero bytes are valid.
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `path` is NUL-terminated and `stat` is valid for writes during the call.
    if unsafe { libc::statfs(path.as_ptr(), &mut stat) } != 0 {
        return (None, None);
    }
    let block_size = u64::from(stat.f_bsize);
    (
        stat.f_blocks.checked_mul(block_size),
        stat.f_bavail.checked_mul(block_size),
    )
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn disk_capacity(_path: &Path) -> (Option<u64>, Option<u64>) {
    (None, None)
}
