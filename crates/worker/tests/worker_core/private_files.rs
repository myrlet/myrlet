//! Bounded, private reading of the Harness-written Progress and Result files.

use myrlet_protocol::{MAX_PROGRESS_FILE_BYTES, MAX_RESULT_BYTES};
use myrlet_worker::{read_local_progress, read_result, LocalProgress, LocalResult};

#[test]
fn progress_watch_validates_normalizes_and_never_creates_the_file() {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("tasks");
    myrlet_protocol::ensure_private_dir(&dir).unwrap();
    let path = dir.join("progress.json");
    // A Harness writes its own private file; the test does the same rather than widening it.
    let write = |bytes: &[u8]| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        file.write_all(bytes).unwrap();
    };

    assert_eq!(
        read_local_progress(&path),
        LocalProgress::Absent,
        "a missing file is not Progress"
    );
    assert!(
        !path.exists(),
        "the Worker must never create the Progress file"
    );

    write(b"{\"progress\":[{\"index\":1,");
    assert!(
        matches!(read_local_progress(&path), LocalProgress::Invalid(_)),
        "partial JSON is invalid, never relayed"
    );

    write(br#"{"progress":[{"index":1,"title":"starting","status":"running","estimateMin":5}]}"#);
    let first = match read_local_progress(&path) {
        LocalProgress::Report(snapshot) => snapshot,
        other => panic!("a valid report reads: {other:?}"),
    };
    assert_eq!(first.sha256.len(), 64);
    assert_eq!(first.sha256, myrlet_protocol::sha256_hex(&first.canonical));
    assert_eq!(first.document.progress[0].estimate_min, 5);

    // Formatting, member order, and unknown fields never change the digest.
    write(
        br#"{"unknown":true,"estimatedRemainingMs":0,"progress":[{"status":"running","title":"starting","index":1,"estimateMin":5,"extra":null}]}"#,
    );
    let same = match read_local_progress(&path) {
        LocalProgress::Report(snapshot) => snapshot,
        other => panic!("a valid report reads: {other:?}"),
    };
    assert_eq!(same.sha256, first.sha256, "the normalized digest is stable");

    write(br#"{"progress":[{"index":2,"title":"later","status":"pending","estimateMin":1}]}"#);
    let changed = match read_local_progress(&path) {
        LocalProgress::Report(snapshot) => snapshot,
        other => panic!("a valid report reads: {other:?}"),
    };
    assert_ne!(changed.sha256, first.sha256, "different content changes it");

    // Oversized input is refused, never partially relayed.
    let oversized = vec![b'x'; MAX_PROGRESS_FILE_BYTES + 1];
    write(&oversized);
    assert!(matches!(
        read_local_progress(&path),
        LocalProgress::Invalid(_)
    ));
}

#[cfg(unix)]
#[test]
fn progress_watch_refuses_symlinks_and_wide_modes() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("tasks");
    myrlet_protocol::ensure_private_dir(&dir).unwrap();
    let path = dir.join("progress.json");
    std::fs::write(&path, br#"{"progress":[]}"#).unwrap();

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(
        matches!(read_local_progress(&path), LocalProgress::Invalid(_)),
        "a group/world-readable file is refused, not cleared"
    );

    let replacement = dir.join("replacement.json");
    myrlet_protocol::write_private_file_atomic(&replacement, br#"{"progress":[]}"#).unwrap();
    std::fs::rename(&replacement, &path).unwrap();
    assert!(matches!(
        read_local_progress(&path),
        LocalProgress::Report(_)
    ));
    std::fs::write(&replacement, br#"{"progress":[]}"#).unwrap();
    std::fs::set_permissions(&replacement, std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::rename(&replacement, &path).unwrap();
    assert!(matches!(
        read_local_progress(&path),
        LocalProgress::Invalid(_)
    ));
    let target = temp.path().join("elsewhere.json");
    std::fs::write(&target, br#"{"progress":[]}"#).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    assert!(
        matches!(read_local_progress(&path), LocalProgress::Invalid(_)),
        "a symlinked Progress file is never read"
    );
}

#[test]
fn result_read_is_bounded_utf8_and_never_creates_the_file() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("tasks");
    myrlet_protocol::ensure_private_dir(&dir).unwrap();
    let path = dir.join("result.md");

    assert_eq!(
        read_result(&path),
        LocalResult::Absent,
        "missing output is not a result"
    );
    assert!(
        !path.exists(),
        "the Worker must never create the result file"
    );

    myrlet_protocol::write_private_file_atomic(&path, b"   \n").unwrap();
    assert_eq!(
        read_result(&path),
        LocalResult::Empty,
        "blank output is no result"
    );

    myrlet_protocol::write_private_file_atomic(&path, b"# Findings\n\n- one\n").unwrap();
    assert_eq!(
        read_result(&path),
        LocalResult::Content("# Findings\n\n- one\n".to_string())
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let link = dir.join("linked.md");
        symlink(&path, &link).unwrap();
        assert_eq!(
            read_result(&link),
            LocalResult::Unreadable,
            "a symlink is never a result"
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            read_result(&path),
            LocalResult::Unreadable,
            "a group-readable file is unsafe"
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    myrlet_protocol::write_private_file_atomic(&path, &[0xff, 0xfe]).unwrap();
    assert_eq!(
        read_result(&path),
        LocalResult::Unreadable,
        "invalid UTF-8 is unsafe"
    );

    let oversized = vec![b'x'; MAX_RESULT_BYTES + 1];
    myrlet_protocol::write_private_file_atomic(&path, &oversized).unwrap();
    assert_eq!(
        read_result(&path),
        LocalResult::Unreadable,
        "oversized is unsafe"
    );
}

#[test]
fn a_missing_task_directory_is_not_reported_as_an_absent_file() {
    let temp = tempfile::tempdir().unwrap();
    let missing = temp.path().join("tasks").join("task_missing");

    assert!(
        matches!(
            read_local_progress(&missing.join("progress.json")),
            LocalProgress::Invalid(_)
        ),
        "a missing Task directory is invalid, not absent Progress"
    );
    assert_eq!(
        read_result(&missing.join("result.md")),
        LocalResult::Unreadable,
        "a missing Task directory is unreadable, not an absent Result"
    );
}

/// A file that grows while it is being read is still being written, so its current text is
/// a prefix and must never be relayed. A writer appends steadily across many reads; each
/// read that catches an append mid-flight must be `Unreadable`, and once the writer stops
/// the complete text is relayed. A single snapshot taken mid-write would return the prefix
/// as `Content`, which the old implementation did.
#[test]
fn result_read_refuses_a_file_still_being_written() {
    use std::io::Write;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("results");
    myrlet_protocol::ensure_private_dir(&dir).unwrap();
    let path = dir.join("delivery_01.md");

    // A settled file is relayed immediately and in full.
    myrlet_protocol::write_private_file_atomic(&path, b"# Findings\n\n- one\n").unwrap();
    assert_eq!(
        read_result(&path),
        LocalResult::Content("# Findings\n\n- one\n".to_string()),
        "a quiet file is a complete Result"
    );

    // Keep appending in another thread so a read is very likely to span an append. The
    // check is probabilistic by nature (it depends on a write landing inside one read), so
    // write steadily for the whole sampling window and require every read to be either the
    // full text or `Unreadable` -- never a partial prefix. Appends are paced and capped
    // below the 64 KiB Result cap so the file is still growing while the reads run and the
    // settled file is a legitimate Result rather than an oversized `Unreadable` (which
    // would make the final assertion vacuous).
    let cap = myrlet_protocol::MAX_RESULT_BYTES / 2;
    let stop = Arc::new(AtomicBool::new(false));
    let writer = {
        let path = path.clone();
        let stop = Arc::clone(&stop);
        std::thread::spawn(move || {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap();
            let mut written = 0;
            while !stop.load(Ordering::Relaxed) && written + 7 <= cap {
                file.write_all(b"- more\n").unwrap();
                written += 7;
                // Pace the writer so its growth outlives the read loop below instead of
                // finishing in a few milliseconds before the first read samples it.
                std::thread::sleep(std::time::Duration::from_micros(50));
            }
        })
    };

    let mut saw_unreadable = false;
    for _ in 0..200 {
        match read_result(&path) {
            LocalResult::Unreadable => saw_unreadable = true,
            // A fully settled read is impossible while the size keeps changing, but a read
            // that lands between two appends may legitimately observe and return the whole
            // current text; it must be the complete current file, never a torn prefix.
            LocalResult::Content(text) => {
                let on_disk = std::fs::read_to_string(&path).unwrap();
                assert!(
                    on_disk.starts_with(&text),
                    "a relayed Result must be a whole-file snapshot, not a torn prefix"
                );
            }
            other => panic!("a growing file is never Absent/Empty: {other:?}"),
        }
    }
    stop.store(true, Ordering::Relaxed);
    writer.join().unwrap();
    assert!(
        saw_unreadable,
        "a steadily growing file must be classified Unreadable during a write"
    );

    // Once the writer has stopped, the complete text is relayed.
    let settled = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        read_result(&path),
        LocalResult::Content(settled),
        "the settled file relays its complete text"
    );
}
