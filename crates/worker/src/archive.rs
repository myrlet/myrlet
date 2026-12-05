//! Compress the exact Harness stdout into one deterministic gzip stream for the Hub.
//!
//! The archive is parser-independent: it reads the bytes as-is, including malformed lines,
//! unknown event types, and a final line without a newline. The gzip header is the default
//! (zero mtime), so recompressing the same file after a restart yields the same bytes and a
//! partially acknowledged upload can resume from its offset. Both the raw and compressed
//! streams are bounded by fixed constants; an oversized stream is refused before any upload,
//! never truncated.

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

use base64::Engine;
use flate2::write::GzEncoder;
use flate2::Compression;
use myrlet_protocol::{
    hex_lower, ArchiveChunkRequest, MAX_ARCHIVE_CHUNK_BYTES, MAX_ARCHIVE_COMPRESSED_BYTES,
    MAX_ARCHIVE_UNCOMPRESSED_BYTES,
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

/// Compress the exact bytes of `events.jsonl`; a missing file is an empty stream.
///
/// A missing file means the Harness emitted no stdout, not that the archive is absent: the
/// Hub can still confirm and reproduce a zero-byte archive. A stream beyond the fixed raw or
/// compressed bound is refused with an error and the local file is left untouched.
pub fn compress_events(path: &Path) -> std::io::Result<CompressedArchive> {
    let mut hasher = Sha256::new();
    let mut raw_length = 0u64;
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    match File::open(path) {
        Ok(mut file) => {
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
                encoder.write_all(&buffer[..read])?;
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let compressed = encoder.finish()?;
    if compressed.len() as u64 > MAX_ARCHIVE_COMPRESSED_BYTES {
        return Err(too_large(
            "compressed Harness stdout exceeds the fixed archive bound",
        ));
    }
    Ok(CompressedArchive {
        raw_length,
        raw_sha256: hex_lower(hasher.finalize()),
        compressed,
    })
}

/// One bounded wire chunk at a compressed byte offset.
///
/// `None` when `offset` is at or past the end of the stream. A caller that lost its upload
/// progress can request offset zero again to learn the Hub-acknowledged prefix from the
/// receipt.
pub fn chunk_at(compressed: &[u8], offset: u64) -> Option<ArchiveChunkRequest> {
    let start = usize::try_from(offset).ok()?;
    let remaining = compressed.get(start..)?;
    if remaining.is_empty() {
        return None;
    }
    let end = remaining.len().min(MAX_ARCHIVE_CHUNK_BYTES);
    Some(ArchiveChunkRequest {
        offset,
        data_base64: base64::engine::general_purpose::STANDARD.encode(&remaining[..end]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::GzDecoder;

    fn decompress(bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        GzDecoder::new(bytes).read_to_end(&mut out).unwrap();
        out
    }

    #[test]
    fn exact_bytes_round_trip_including_malformed_and_unterminated_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        let raw = b"{\"type\":\"unknown\",\"nested\":{\"a\":1}}\r\nnot json\n{\"type\":\"result\"}";
        std::fs::write(&path, raw).unwrap();
        let archive = compress_events(&path).unwrap();
        assert_eq!(archive.raw_length, raw.len() as u64);
        assert_eq!(archive.raw_sha256, myrlet_protocol::sha256_hex(raw));
        assert_eq!(decompress(&archive.compressed), raw);
    }

    #[test]
    fn a_missing_file_is_an_empty_archive_and_recompresses_deterministically() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.jsonl");
        let first = compress_events(&path).unwrap();
        let second = compress_events(&path).unwrap();
        assert_eq!(first.raw_length, 0);
        assert_eq!(first.raw_sha256, myrlet_protocol::sha256_hex(b""));
        assert_eq!(first.compressed, second.compressed, "gzip is deterministic");
        assert!(decompress(&first.compressed).is_empty());
    }

    #[test]
    fn chunks_are_bounded_and_cover_the_stream_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        let mut raw = vec![0u8; MAX_ARCHIVE_CHUNK_BYTES * 2 + 17];
        let mut state = 1u32;
        for byte in &mut raw {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *byte = (state >> 24) as u8;
        }
        std::fs::write(&path, &raw).unwrap();
        let archive = compress_events(&path).unwrap();
        let mut joined = Vec::new();
        let mut offset = 0u64;
        let mut seen = 0;
        while let Some(chunk) = chunk_at(&archive.compressed, offset) {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(chunk.data_base64.as_bytes())
                .unwrap();
            assert!(!bytes.is_empty());
            assert!(bytes.len() <= MAX_ARCHIVE_CHUNK_BYTES);
            assert_eq!(chunk.offset, offset);
            offset += bytes.len() as u64;
            seen += 1;
            joined.extend_from_slice(&bytes);
        }
        assert!(seen >= 2);
        assert_eq!(joined, archive.compressed);
        assert!(chunk_at(&archive.compressed, offset).is_none());
    }

    #[test]
    fn an_oversized_harness_stdout_is_refused_without_truncating_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        let file = File::create(&path).unwrap();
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
        let dir = tempfile::tempdir().unwrap();
        for (name, raw) in [("claude", claude), ("codex", codex), ("pi", pi)] {
            let path = dir.path().join(format!("{name}.jsonl"));
            std::fs::write(&path, raw).unwrap();
            let archive = compress_events(&path).unwrap();
            assert_eq!(archive.raw_length, raw.len() as u64, "{name} length");
            assert_eq!(
                archive.raw_sha256,
                myrlet_protocol::sha256_hex(raw.as_bytes()),
                "{name} digest"
            );
            assert_eq!(
                decompress(&archive.compressed),
                raw.as_bytes(),
                "{name} bytes"
            );
        }
    }
}
