//! Task archive fixtures shared by the standalone store test binaries.

use std::io::Write;

use flate2::write::GzEncoder;
use flate2::Compression;

/// Gzip `bytes` for archive upload.
pub fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

/// An intentionally absent Artifacts root for retention tests.
pub fn artifacts_root() -> std::path::PathBuf {
    std::path::PathBuf::from("/nonexistent-myrlet-artifacts")
}
