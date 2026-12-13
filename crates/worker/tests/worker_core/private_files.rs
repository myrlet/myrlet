//! Bounded, private reading of the Harness-written Progress and Result files.

use execution::{read_local_progress, read_result, LocalProgress, LocalResult};
use protocol::{MAX_PROGRESS_FILE_BYTES, MAX_RESULT_BYTES};

#[test]
fn progress_watch_validates_normalizes_and_never_creates_the_file() {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("tasks");
    protocol::ensure_private_dir(&dir).unwrap();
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
    assert_eq!(first.sha256, protocol::sha256_hex(&first.canonical));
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
    protocol::ensure_private_dir(&dir).unwrap();
    let path = dir.join("progress.json");
    std::fs::write(&path, br#"{"progress":[]}"#).unwrap();

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(
        matches!(read_local_progress(&path), LocalProgress::Invalid(_)),
        "a group/world-readable file is refused, not cleared"
    );

    let replacement = dir.join("replacement.json");
    protocol::write_private_file_atomic(&replacement, br#"{"progress":[]}"#).unwrap();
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
    protocol::ensure_private_dir(&dir).unwrap();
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

    protocol::write_private_file_atomic(&path, b"   \n").unwrap();
    assert_eq!(
        read_result(&path),
        LocalResult::Empty,
        "blank output is no result"
    );

    protocol::write_private_file_atomic(&path, b"# Findings\n\n- one\n").unwrap();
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
    protocol::write_private_file_atomic(&path, &[0xff, 0xfe]).unwrap();
    assert_eq!(
        read_result(&path),
        LocalResult::Unreadable,
        "invalid UTF-8 is unsafe"
    );

    let oversized = vec![b'x'; MAX_RESULT_BYTES + 1];
    protocol::write_private_file_atomic(&path, &oversized).unwrap();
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

/// Stable snapshots before and after an append are both valid. The interleaved
/// metadata reads are exercised deterministically in result_watch's unit test.
#[test]
fn result_read_tracks_the_complete_contents_after_an_append() {
    use std::io::Write;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("results");
    protocol::ensure_private_dir(&dir).unwrap();
    let path = dir.join("delivery_01.md");

    // A settled file is relayed immediately and in full.
    protocol::write_private_file_atomic(&path, b"# Findings\n\n- one\n").unwrap();
    assert_eq!(
        read_result(&path),
        LocalResult::Content("# Findings\n\n- one\n".to_string()),
        "a quiet file is a complete Result"
    );

    std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"- two\n")
        .unwrap();
    assert_eq!(
        read_result(&path),
        LocalResult::Content("# Findings\n\n- one\n- two\n".into())
    );
}
