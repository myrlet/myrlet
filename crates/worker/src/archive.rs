//! Compress the exact Harness stdout into one deterministic gzip stream for the Hub.
//!
//! The archive is parser-independent: it reads the bytes as-is, including malformed lines,
//! unknown event types, and a final line without a newline. The gzip header is the default
//! (zero mtime), so a retry produces the same whole object.

use std::io::{Read, Write};
use std::path::Path;

use flate2::write::GzEncoder;
use flate2::Compression;
use protocol::{
    hex_lower, ArchiveMetadata, MAX_ARCHIVE_COMPRESSED_BYTES, MAX_ARCHIVE_UNCOMPRESSED_BYTES,
};
use sha2::{Digest, Sha256};

/// One compressed archive plus the exact uncompressed facts used for final verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompressedArchive {
    pub raw_length: u64,
    pub raw_sha256: String,
    pub compressed: Vec<u8>,
}

fn too_large(message: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, message)
}

fn read_events(
    path: &Path,
    mut on_chunk: impl FnMut(&[u8]) -> std::io::Result<()>,
) -> std::io::Result<(u64, String)> {
    let mut hasher = Sha256::new();
    let mut raw_length = 0u64;
    let mut file = match crate::private_file::open_private_readonly(path) {
        Ok(file) => Some(file),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    if let Some(file) = file.as_mut() {
        // Check the size first so a huge stdout is refused before it is read.
        if file.metadata()?.len() > MAX_ARCHIVE_UNCOMPRESSED_BYTES {
            return Err(too_large(
                "Harness stdout exceeds the fixed uncompressed archive bound",
            ));
        }
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            raw_length = raw_length.saturating_add(read as u64);
            if raw_length > MAX_ARCHIVE_UNCOMPRESSED_BYTES {
                return Err(too_large(
                    "Harness stdout exceeds the fixed uncompressed archive bound",
                ));
            }
            hasher.update(&buffer[..read]);
            on_chunk(&buffer[..read])?;
        }
    }
    Ok((raw_length, hex_lower(hasher.finalize())))
}

/// Read the exact uncompressed length and SHA-256 without constructing a gzip stream.
pub fn archive_source_metadata(path: &Path) -> std::io::Result<ArchiveMetadata> {
    let (raw_length, raw_sha256) = read_events(path, |_| Ok(()))?;
    Ok(ArchiveMetadata {
        raw_length,
        raw_sha256,
    })
}

/// Compress the exact bytes of `events.jsonl`; a missing file is an empty stream.
///
/// A missing file means the Harness emitted no stdout, not that the archive is absent: the
/// Hub can still confirm and reproduce a zero-byte archive. A stream beyond the fixed raw or
/// compressed bound is refused with an error and the local file is left untouched.
pub fn compress_events(path: &Path) -> std::io::Result<CompressedArchive> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    let (raw_length, raw_sha256) = read_events(path, |chunk| {
        encoder.write_all(chunk)?;
        if encoder.get_ref().len() as u64 > MAX_ARCHIVE_COMPRESSED_BYTES {
            return Err(too_large("compressed archive exceeds the size limit"));
        }
        Ok(())
    })?;
    let compressed = encoder.finish()?;
    if compressed.len() as u64 > MAX_ARCHIVE_COMPRESSED_BYTES {
        return Err(too_large(
            "compressed Harness stdout exceeds the fixed archive bound",
        ));
    }
    Ok(CompressedArchive {
        raw_length,
        raw_sha256,
        compressed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::GzDecoder;

    fn private_tempdir() -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        directory
    }

    fn decompress(bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        GzDecoder::new(bytes).read_to_end(&mut out).unwrap();
        out
    }

    #[test]
    fn exact_bytes_round_trip_including_malformed_and_unterminated_lines() {
        let dir = private_tempdir();
        let path = dir.path().join("events.jsonl");
        let raw = b"{\"type\":\"unknown\",\"nested\":{\"a\":1}}\r\nnot json\n{\"type\":\"result\"}";
        protocol::write_private_file_atomic(&path, raw).unwrap();
        let archive = compress_events(&path).unwrap();
        assert_eq!(archive.raw_length, raw.len() as u64);
        assert_eq!(archive.raw_sha256, protocol::sha256_hex(raw));
        assert_eq!(decompress(&archive.compressed), raw);
    }

    #[test]
    fn a_missing_file_is_an_empty_archive_and_recompresses_deterministically() {
        let dir = private_tempdir();
        let path = dir.path().join("missing.jsonl");
        let first = compress_events(&path).unwrap();
        let second = compress_events(&path).unwrap();
        assert_eq!(first.raw_length, 0);
        assert_eq!(first.raw_sha256, protocol::sha256_hex(b""));
        assert_eq!(first.compressed, second.compressed, "gzip is deterministic");
        assert!(decompress(&first.compressed).is_empty());
    }

    #[test]
    fn an_oversized_harness_stdout_is_refused_without_truncating_the_file() {
        use std::os::unix::fs::OpenOptionsExt;

        let dir = private_tempdir();
        let path = dir.path().join("events.jsonl");
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        file.set_len(MAX_ARCHIVE_UNCOMPRESSED_BYTES + 1).unwrap();
        drop(file);
        let error = compress_events(&path).expect_err("oversized stdout is refused");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            MAX_ARCHIVE_UNCOMPRESSED_BYTES + 1,
            "the local stdout is never truncated"
        );
    }

    #[test]
    fn representative_claude_codex_and_pi_streams_round_trip_byte_for_byte() {
        // Synthetic, harness-shaped fixtures: an unknown event, a malformed line, a
        // coalesced delta, and a final line without a newline in each stream.
        let claude = concat!(
            "{\"type\":\"system\",\"subtype\":\"init\",\"model\":\"m\",\"session_id\":\"s\"}\n",
            "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"hi\"}]}}\n",
            "{\"type\":\"unknown_future_event\",\"payload\":{\"nested\":true}}\n",
            "not json\n",
            "{\"type\":\"system\",\"subtype\":\"thinking_tokens\",\"estimated_tokens_delta\":1}\n",
            "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"done\"",
        );
        let codex = concat!(
            "{\"type\":\"thread.started\",\"thread_id\":\"t\"}\n",
            "{\"type\":\"item.completed\",\"item\":{\"id\":\"e\",\"type\":\"error\",\"message\":\"bad\"}}\n",
            "{\"type\":\"item.completed\",\"item\":{\"id\":\"r\",\"type\":\"reasoning\",\"text\":\"hidden\"}}\n",
            "not json\n",
            "{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":1}}",
        );
        let pi = concat!(
            "{\"type\":\"session\",\"id\":\"s\"}\n",
            "{\"type\":\"message_update\",\"assistantMessageEvent\":{\"type\":\"text_delta\",\"delta\":\"a\"}}\n",
            "{\"type\":\"unknown_event\"}\n",
            "not json\n",
            "{\"type\":\"message_end\",\"message\":{\"role\":\"assistant\",\"content\":[]}}",
        );
        let dir = private_tempdir();
        for (name, raw) in [("claude", claude), ("codex", codex), ("pi", pi)] {
            let path = dir.path().join(format!("{name}.jsonl"));
            protocol::write_private_file_atomic(&path, raw.as_bytes()).unwrap();
            let archive = compress_events(&path).unwrap();
            assert_eq!(archive.raw_length, raw.len() as u64, "{name} length");
            assert_eq!(
                archive.raw_sha256,
                protocol::sha256_hex(raw.as_bytes()),
                "{name} digest"
            );
            assert_eq!(
                decompress(&archive.compressed),
                raw.as_bytes(),
                "{name} bytes"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_events_are_not_followed_to_a_sibling() {
        use std::os::unix::fs::symlink;

        let dir = private_tempdir();
        let sibling = dir.path().join("sibling.jsonl");
        let events = dir.path().join("events.jsonl");
        protocol::write_private_file_atomic(&sibling, b"sibling bytes\n").unwrap();
        symlink(&sibling, &events).unwrap();

        assert!(compress_events(&events).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn fifo_events_are_rejected_without_blocking() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::OpenOptionsExt;
        use std::sync::mpsc;

        let dir = private_tempdir();
        let path = dir.path().join("events.jsonl");
        let path_c = CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: `path_c` is a valid NUL-terminated path in a live temporary directory.
        assert_eq!(unsafe { libc::mkfifo(path_c.as_ptr(), 0o600) }, 0);

        let (sender, receiver) = mpsc::channel();
        let reader_path = path.clone();
        let reader = std::thread::spawn(move || {
            let _ = sender.send(compress_events(&reader_path));
        });
        let result = receiver
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap_or_else(|_| {
                // Release a regression that opened the FIFO before failing this test.
                let _writer = std::fs::OpenOptions::new()
                    .write(true)
                    .custom_flags(libc::O_NONBLOCK)
                    .open(&path);
                panic!("compress_events blocked on a FIFO");
            });
        reader.join().unwrap();

        assert!(result.is_err());
    }
}
