//! Backup streaming regression: preserve archive format while bounding in-memory state.

use std::alloc::{GlobalAlloc, Layout, System};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicIsize, Ordering};

use flate2::read::GzDecoder;
use protocol::{ensure_private_dir, sha256_hex, write_private_file_atomic};
use serde::Serialize;
use store::backup::create_backup;
use store::HubStore;
use tar::EntryType;

const T0: i64 = 1_764_070_000_000;
const FILE_COUNT: usize = 20_000;
const MAX_BACKUP_HEAP_BYTES: usize = 512 * 1024;

struct TrackingAllocator;

static LIVE_BYTES: AtomicIsize = AtomicIsize::new(0);
static PEAK_BYTES: AtomicIsize = AtomicIsize::new(0);

#[global_allocator]
static ALLOCATOR: TrackingAllocator = TrackingAllocator;

fn record_allocation(delta: isize) {
    let current = LIVE_BYTES.fetch_add(delta, Ordering::Relaxed) + delta;
    PEAK_BYTES.fetch_max(current, Ordering::Relaxed);
}

// SAFETY: every operation delegates to the system allocator and only tracks requested sizes.
unsafe impl GlobalAlloc for TrackingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: delegating an unchanged layout to the system allocator.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            record_allocation(layout.size() as isize);
        }
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: delegating an unchanged layout to the system allocator.
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if !pointer.is_null() {
            record_allocation(layout.size() as isize);
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: the caller transfers ownership of a pointer from this allocator.
        unsafe { System.dealloc(pointer, layout) };
        record_allocation(-(layout.size() as isize));
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the caller guarantees `pointer` is owned by this allocator with `layout`.
        let resized = unsafe { System.realloc(pointer, layout, new_size) };
        if !resized.is_null() {
            record_allocation(new_size as isize - layout.size() as isize);
        }
        resized
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExpectedManifest {
    format_version: u32,
    created_at_ms: i64,
    hub_version: &'static str,
    files: Vec<ExpectedFile>,
    excluded: [&'static str; 3],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExpectedFile {
    path: String,
    size_bytes: u64,
    sha256: String,
}

fn write_tiny_private_file(path: &Path) {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(b"x").unwrap();
}

#[test]
fn backup_streams_large_file_index_and_preserves_archive_format() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = root.path().join("hub");
    drop(HubStore::open(&hub_dir.join("hub.sqlite")).unwrap());

    let archives = hub_dir.join("archives");
    ensure_private_dir(&archives).unwrap();
    for index in 0..FILE_COUNT {
        write_tiny_private_file(&archives.join(format!("task-stream-{index:05}.gz")));
    }
    write_private_file_atomic(
        &hub_dir.join("hub.yaml"),
        b"bindAddr: 127.0.0.1:4140\nuiEnabled: false\n",
    )
    .unwrap();
    let artifact_dir = hub_dir.join("artifacts").join("task-stream");
    ensure_private_dir(&hub_dir.join("artifacts")).unwrap();
    ensure_private_dir(&artifact_dir).unwrap();
    write_private_file_atomic(&artifact_dir.join("artifact-stream"), b"artifact bytes").unwrap();

    let output = root.path().join("backup.tar.gz");
    let baseline = LIVE_BYTES.load(Ordering::Relaxed);
    PEAK_BYTES.store(baseline, Ordering::Relaxed);
    let summary = create_backup(&hub_dir, &output, T0).unwrap();
    let peak_increment = usize::try_from(PEAK_BYTES.load(Ordering::Relaxed) - baseline).unwrap();
    assert!(
        peak_increment < MAX_BACKUP_HEAP_BYTES,
        "backup allocated {peak_increment} bytes for {FILE_COUNT} files; expected below {MAX_BACKUP_HEAP_BYTES}"
    );

    assert_eq!(summary.files as usize, FILE_COUNT + 3);
    assert_eq!(
        fs::metadata(&output).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let compressed = fs::read(&output).unwrap();
    assert_eq!(summary.bytes, compressed.len() as u64);
    assert_eq!(summary.sha256, sha256_hex(&compressed));

    let mut paths = Vec::new();
    let mut files = Vec::new();
    let mut manifest_bytes = None;
    let decoder = GzDecoder::new(compressed.as_slice());
    let mut archive = tar::Archive::new(decoder);
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        assert_eq!(entry.header().entry_type(), EntryType::Regular);
        assert_eq!(entry.header().mode().unwrap(), 0o600);
        assert_eq!(entry.header().mtime().unwrap(), T0 as u64 / 1000);
        let expected_size = entry.header().size().unwrap();
        let path = entry.path().unwrap().to_string_lossy().into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes.len() as u64, expected_size);
        if path == "manifest.json" {
            manifest_bytes = Some(bytes);
        } else {
            files.push(ExpectedFile {
                path: path.clone(),
                size_bytes: bytes.len() as u64,
                sha256: sha256_hex(&bytes),
            });
        }
        paths.push(path);
    }

    assert_eq!(paths.last().map(String::as_str), Some("manifest.json"));
    let mut sorted = paths[..paths.len() - 1].to_vec();
    sorted.sort();
    assert_eq!(&paths[..paths.len() - 1], sorted.as_slice());
    assert_eq!(files.len(), FILE_COUNT + 3);

    let expected_manifest = ExpectedManifest {
        format_version: 1,
        created_at_ms: T0,
        hub_version: env!("CARGO_PKG_VERSION"),
        files,
        excluded: ["admin.sock", "hub.lock", "mcp-events.key"],
    };
    assert_eq!(
        manifest_bytes.unwrap(),
        serde_json::to_vec_pretty(&expected_manifest).unwrap()
    );
}
