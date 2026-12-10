//! Path-resolution coverage for the three supported Harnesses. Fixtures are the verified
//! directory and filename conventions; no record is ever read, so a fixture can be empty.

use std::path::Path;

use super::{resolve, ResolveError, SessionIoError};
use crate::harness::{HarnessKind, Layout};

const PI_ID: &str = "01a25bc1-5289-7282-9c87-d045a208186b";
const CODEX_ID: &str = "01a25bc2-3ab3-78c3-b0fb-49324449d960";
const CLAUDE_ID: &str = "3fb29c77-5f95-4947-be45-a27e011ed77c";

fn write(dir: &Path, name: &str) -> std::path::PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, b"").unwrap();
    path
}

/// A path with symlinked prefixes resolved, so `/var` and `/private/var` compare equal.
fn canonical(path: &Path) -> std::path::PathBuf {
    path.canonicalize().unwrap()
}

fn task_dir(root: &Path) -> std::path::PathBuf {
    let dir = root.join("task");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn cwd_dir(layout: Layout, task: &Path) -> String {
    let resolved = task.canonicalize().unwrap();
    let text = resolved.to_str().unwrap();
    match layout {
        Layout::Pi => format!("--{}--", text.trim_start_matches('/').replace('/', "-")),
        Layout::Claude => text.replace(['/', '.', ' '], "-"),
        Layout::Codex => unreachable!(),
    }
}

#[test]
fn a_pi_session_resolves_from_its_cwd_directory() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let path = write(
        &root.join(cwd_dir(Layout::Pi, &task)),
        &format!("2026-12-09T17-02-05-961Z_{PI_ID}.jsonl"),
    );

    let resolved = resolve(HarnessKind::Pi, &root, Some(PI_ID), &task).expect("resolve");

    assert_eq!(resolved.session_id, PI_ID);
    assert_eq!(canonical(&resolved.path), canonical(&path));
}

#[test]
fn a_claude_session_resolves_by_its_filename() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("projects");
    let path = write(
        &root.join(cwd_dir(Layout::Claude, &task)),
        &format!("{CLAUDE_ID}.jsonl"),
    );

    let resolved = resolve(HarnessKind::Claude, &root, Some(CLAUDE_ID), &task).expect("resolve");

    assert_eq!(canonical(&resolved.path), canonical(&path));
}

#[test]
fn a_codex_rollout_resolves_under_its_date_partition() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let path = write(
        &root.join("2026/12/10"),
        &format!("rollout-2026-12-10T01-03-06-{CODEX_ID}.jsonl"),
    );

    let resolved = resolve(HarnessKind::Codex, &root, Some(CODEX_ID), &task).expect("resolve");

    assert_eq!(canonical(&resolved.path), canonical(&path));
}

#[test]
fn concurrent_tasks_in_one_directory_resolve_their_own_files() {
    let temp = tempfile::tempdir().unwrap();
    let task_a = temp.path().join("task-a");
    let task_b = temp.path().join("task-b");
    std::fs::create_dir(&task_a).unwrap();
    std::fs::create_dir(&task_b).unwrap();
    let root = temp.path().join("sessions");
    let a = write(
        &root.join(cwd_dir(Layout::Pi, &task_a)),
        &format!("2026-12-09T17-02-05-961Z_{PI_ID}.jsonl"),
    );
    let b = write(
        &root.join(cwd_dir(Layout::Pi, &task_b)),
        &format!("2026-12-09T18-00-00-000Z_{CODEX_ID}.jsonl"),
    );

    assert_eq!(
        canonical(
            &resolve(HarnessKind::Pi, &root, Some(PI_ID), &task_a)
                .unwrap()
                .path
        ),
        canonical(&a)
    );
    assert_eq!(
        canonical(
            &resolve(HarnessKind::Pi, &root, Some(CODEX_ID), &task_b)
                .unwrap()
                .path
        ),
        canonical(&b)
    );
}

#[test]
fn unrelated_and_manually_created_sessions_are_never_selected() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let dir = root.join(cwd_dir(Layout::Pi, &task));
    write(&dir, "2026-12-01T00-00-00-000Z_other-session.jsonl");
    write(&dir, "2026-11-01T00-00-00-000Z_manual.jsonl");
    let mine = write(&dir, &format!("2026-12-09T17-02-05-961Z_{PI_ID}.jsonl"));

    let resolved = resolve(HarnessKind::Pi, &root, Some(PI_ID), &task).unwrap();

    assert_eq!(canonical(&resolved.path), canonical(&mine));
}

#[test]
fn a_missing_directory_is_unavailable() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let missing = temp.path().join("does-not-exist");

    assert_eq!(
        resolve(HarnessKind::Pi, &missing, Some(PI_ID), &task),
        Err(ResolveError::RootUnavailable)
    );
}

#[test]
fn a_directory_that_is_a_file_is_unavailable() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let file = write(temp.path(), "not-a-dir");

    assert_eq!(
        resolve(HarnessKind::Pi, &file, Some(PI_ID), &task),
        Err(ResolveError::RootUnavailable)
    );
}

#[test]
fn an_absent_session_id_or_session_file_is_explicit() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    std::fs::create_dir_all(&root).unwrap();

    assert_eq!(
        resolve(HarnessKind::Pi, &root, None, &task),
        Err(ResolveError::NoSessionId)
    );
    assert_eq!(
        resolve(HarnessKind::Pi, &root, Some(PI_ID), &task),
        Err(ResolveError::NotFound)
    );
}

#[test]
fn a_traversing_session_id_is_refused_before_any_search() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());

    for id in ["../escape", "a/b", "..", "", "x".repeat(129).as_str()] {
        assert_eq!(
            resolve(HarnessKind::Pi, temp.path(), Some(id), &task),
            Err(ResolveError::UnsafeSessionId),
            "id {id:?}"
        );
    }
}

#[test]
fn an_ambiguous_match_is_reported_instead_of_guessed() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    // Neither copy is under the cwd directory, so both are found by the bounded walk.
    write(
        &root.join("copy-a"),
        &format!("2026-12-09T17-02-05-961Z_{PI_ID}.jsonl"),
    );
    write(
        &root.join("copy-b"),
        &format!("2026-12-09T17-02-05-962Z_{PI_ID}.jsonl"),
    );

    assert_eq!(
        resolve(HarnessKind::Pi, &root, Some(PI_ID), &task),
        Err(ResolveError::Ambiguous)
    );
}

#[test]
fn a_symlinked_session_file_is_not_readable() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let real = write(&temp.path().join("outside"), "real.jsonl");
    let dir = root.join(cwd_dir(Layout::Pi, &task));
    std::fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink(
        &real,
        dir.join(format!("2026-12-09T17-02-05-961Z_{PI_ID}.jsonl")),
    )
    .unwrap();

    // A symlinked entry is not a regular file, so it is never counted as a match.
    assert_eq!(
        resolve(HarnessKind::Pi, &root, Some(PI_ID), &task),
        Err(ResolveError::NotFound)
    );
}

#[test]
fn a_symlinked_directory_is_not_descended() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let real = temp.path().join("outside");
    write(&real, &format!("2026-12-09T17-02-05-961Z_{PI_ID}.jsonl"));
    let root = temp.path().join("sessions");
    std::fs::create_dir_all(&root).unwrap();
    std::os::unix::fs::symlink(&real, root.join(cwd_dir(Layout::Pi, &task))).unwrap();

    assert_eq!(
        resolve(HarnessKind::Pi, &root, Some(PI_ID), &task),
        Err(ResolveError::NotFound)
    );
}

#[test]
fn an_unreadable_session_file_reports_a_bounded_reason() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let path = write(
        &root.join(cwd_dir(Layout::Pi, &task)),
        &format!("2026-12-09T17-02-05-961Z_{PI_ID}.jsonl"),
    );
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();

    let result = resolve(HarnessKind::Pi, &root, Some(PI_ID), &task);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

    // Root/CAP_DAC_OVERRIDE can still open it; otherwise the reason is explicit.
    match result {
        Err(ResolveError::NotReadable(SessionIoError::PermissionDenied)) => {}
        Ok(resolved) => assert_eq!(canonical(&resolved.path), canonical(&path)),
        other => panic!("unexpected: {other:?}"),
    }
}

#[test]
fn a_directory_named_like_the_session_is_not_a_match() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("projects");
    let dir = root.join(cwd_dir(Layout::Claude, &task));
    std::fs::create_dir_all(dir.join(format!("{CLAUDE_ID}.jsonl"))).unwrap();

    assert_eq!(
        resolve(HarnessKind::Claude, &root, Some(CLAUDE_ID), &task),
        Err(ResolveError::NotFound)
    );
}

#[test]
fn the_search_is_bounded_by_the_entry_budget() {
    // The resolver must return rather than scan an oversized directory forever.
    let mut search = super::Search {
        layout: Layout::Pi,
        session_id: PI_ID,
        budget: 2,
        found: Vec::new(),
    };
    let temp = tempfile::tempdir().unwrap();
    for index in 0..10 {
        write(temp.path(), &format!("file-{index}"));
    }
    search.list(temp.path());
    assert!(search.found.is_empty());
}
