//! Compress the exact Harness stdout into one deterministic gzip stream for the Hub.
//!
//! The archive is parser-independent: it reads the bytes as-is, including malformed lines,
//! unknown event types, and a final line without a newline. The gzip header is the default
//! (zero mtime), so recompressing the same file after a restart yields the same bytes and a
//! partially acknowledged upload can resume from its offset.

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

use base64::Engine;
use flate2::write::GzEncoder;
use flate2::Compression;
use myrlet_protocol::{ArchiveChunkRequest, MAX_ARCHIVE_CHUNK_BYTES};
use sha2::{Digest, Sha256};

/// One compressed archive plus the exact uncompressed facts used for final verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompressedArchive {
    pub raw_length: u64,
    pub raw_sha256: String,
    pub compressed: Vec<u8>,
}

/// Compress the exact bytes of `events.jsonl`; a missing file is an empty stream.
///
/// A missing file means the Harness emitted no stdout, not that the archive is absent: the
/// Hub can still confirm and reproduce a zero-byte archive.
pub fn compress_events(path: &Path) -> std::io::Result<CompressedArchive> {
    let mut hasher = Sha256::new();
    let mut raw_length = 0u64;
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    match File::open(path) {
        Ok(mut file) => {
            let mut buffer = [0u8; 64 * 1024];
            loop {
                let read = file.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                raw_length += read as u64;
                hasher.update(&buffer[..read]);
                encoder.write_all(&buffer[..read])?;
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let compressed = encoder.finish()?;
    Ok(CompressedArchive {
        raw_length,
        raw_sha256: hex_digest(hasher.finalize()),
        compressed,
    })
}

/// Split the compressed stream into bounded, independently retryable wire chunks.
pub fn chunk_requests(compressed: &[u8]) -> Vec<ArchiveChunkRequest> {
    compressed
        .chunks(MAX_ARCHIVE_CHUNK_BYTES)
        .enumerate()
        .map(|(index, chunk)| ArchiveChunkRequest {
            offset: (index * MAX_ARCHIVE_CHUNK_BYTES) as u64,
            data_base64: base64::engine::general_purpose::STANDARD.encode(chunk),
        })
        .collect()
}

fn hex_digest(digest: impl AsRef<[u8]>) -> String {
    let digest = digest.as_ref();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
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
        let chunks = chunk_requests(&archive.compressed);
        assert!(chunks.len() >= 2);
        let mut joined = Vec::new();
        for (index, chunk) in chunks.iter().enumerate() {
            assert_eq!(chunk.offset, (index * MAX_ARCHIVE_CHUNK_BYTES) as u64);
            joined.extend_from_slice(
                &base64::engine::general_purpose::STANDARD
                    .decode(chunk.data_base64.as_bytes())
                    .unwrap(),
            );
        }
        assert_eq!(joined, archive.compressed);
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
