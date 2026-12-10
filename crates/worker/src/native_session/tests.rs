//! Path-resolution coverage for the three supported Harnesses. Fixtures use the verified
//! directory and filename conventions; no record is ever read, so a fixture can be empty.

use std::path::Path;

use super::{resolve, ResolveError, Search, SessionIoError};
use crate::harness::{HarnessKind, Layout};

const PI_ID: &str = "01a25bc1-5289-7282-9c87-d045a208186b";
const CODEX_ID: &str = "01a25bc2-3ab3-78c3-b0fb-49324449d960";
const CLAUDE_ID: &str = "3fb29c77-5f95-4947-be45-a27e011ed77c";

const PI_STAMP: &str = "2026-12-09T17-02-05-961Z";
const CODEX_STAMP: &str = "2026-12-10T01-03-06";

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
        Layout::Claude => text.replace(['/', '.', '_', ' '], "-"),
        Layout::Codex => unreachable!(),
    }
}

fn pi_name(stamp: &str, id: &str) -> String {
    format!("{stamp}_{id}.jsonl")
}

fn codex_name(stamp: &str, id: &str) -> String {
    format!("rollout-{stamp}-{id}.jsonl")
}

#[test]
fn a_pi_session_resolves_from_its_cwd_directory() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let path = write(
        &root.join(cwd_dir(Layout::Pi, &task)),
        &pi_name(PI_STAMP, PI_ID),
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
    let path = write(&root.join("2026/12/10"), &codex_name(CODEX_STAMP, CODEX_ID));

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
        &pi_name(PI_STAMP, PI_ID),
    );
    let b = write(
        &root.join(cwd_dir(Layout::Pi, &task_b)),
        &pi_name("2026-12-09T18-00-00-000Z", CODEX_ID),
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
fn unrelated_manual_and_backup_copies_are_never_selected() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let dir = root.join(cwd_dir(Layout::Pi, &task));
    write(&dir, "2026-12-01T00-00-00-000Z_other-session.jsonl");
    write(&dir, "2026-11-01T00-00-00-000Z_manual.jsonl");
    // A copy that merely contains the ID must not be treated as the Session.
    write(&dir, &format!("backup_{PI_ID}.jsonl"));
    write(&dir, &format!("2026-12-09T17-02-05-961Z_{PI_ID}.jsonl.bak"));
    let mine = write(&dir, &pi_name(PI_STAMP, PI_ID));

    let resolved = resolve(HarnessKind::Pi, &root, Some(PI_ID), &task).unwrap();

    assert_eq!(canonical(&resolved.path), canonical(&mine));
}

#[test]
fn a_matching_file_outside_the_cwd_directory_is_not_authoritative() {
    // Pi and Claude Code write only under their own working directory. A matching name in
    // another project directory is not this Task's Session and must not be selected.
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    write(&root.join("some-other-project"), &pi_name(PI_STAMP, PI_ID));

    assert_eq!(
        resolve(HarnessKind::Pi, &root, Some(PI_ID), &task),
        Err(ResolveError::NotFound)
    );
}

#[test]
fn a_malformed_pi_filename_is_not_a_match() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let dir = root.join(cwd_dir(Layout::Pi, &task));
    // Wrong separator, non-numeric timestamp, and a stray prefix are all unrelated files.
    write(&dir, &format!("2026-12-09T17-02-05-961Z-{PI_ID}.jsonl"));
    write(&dir, &format!("not-a-stamp_{PI_ID}.jsonl"));
    write(&dir, &format!("x_{PI_STAMP}_{PI_ID}.jsonl"));

    assert_eq!(
        resolve(HarnessKind::Pi, &root, Some(PI_ID), &task),
        Err(ResolveError::NotFound)
    );
}

#[test]
fn a_malformed_codex_rollout_name_is_not_a_match() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let day = root.join("2026/12/10");
    write(&day, &format!("rollout-bad-stamp-{CODEX_ID}.jsonl"));
    write(
        &day,
        &format!("manual-2026-12-10T01-03-06-{CODEX_ID}.jsonl"),
    );
    write(
        &day,
        &format!("rollout-2026-12-10T01-03-06-{CODEX_ID}.jsonl.bak"),
    );

    assert_eq!(
        resolve(HarnessKind::Codex, &root, Some(CODEX_ID), &task),
        Err(ResolveError::NotFound)
    );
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
fn two_matching_files_in_the_authoritative_scope_are_ambiguous() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let dir = root.join(cwd_dir(Layout::Pi, &task));
    write(&dir, &pi_name("2026-12-09T17-02-05-961Z", PI_ID));
    write(&dir, &pi_name("2026-12-09T17-02-05-962Z", PI_ID));

    assert_eq!(
        resolve(HarnessKind::Pi, &root, Some(PI_ID), &task),
        Err(ResolveError::Ambiguous)
    );
}

#[test]
fn a_symlinked_session_file_is_not_a_match() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let real = write(&temp.path().join("outside"), "real.jsonl");
    let dir = root.join(cwd_dir(Layout::Pi, &task));
    std::fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink(&real, dir.join(pi_name(PI_STAMP, PI_ID))).unwrap();

    // A symlinked entry is not a regular file, so it is never counted as a match.
    assert_eq!(
        resolve(HarnessKind::Pi, &root, Some(PI_ID), &task),
        Err(ResolveError::NotFound)
    );
}

#[test]
fn a_symlinked_cwd_directory_is_not_followed() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let real = temp.path().join("outside");
    write(&real, &pi_name(PI_STAMP, PI_ID));
    let root = temp.path().join("sessions");
    std::fs::create_dir_all(&root).unwrap();
    std::os::unix::fs::symlink(&real, root.join(cwd_dir(Layout::Pi, &task))).unwrap();

    assert_eq!(
        resolve(HarnessKind::Pi, &root, Some(PI_ID), &task),
        Err(ResolveError::NotFound)
    );
}

#[test]
fn a_symlinked_codex_date_directory_is_not_followed() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let real = temp.path().join("outside");
    write(&real, &codex_name(CODEX_STAMP, CODEX_ID));
    let root = temp.path().join("sessions");
    std::fs::create_dir_all(root.join("2026/12")).unwrap();
    std::os::unix::fs::symlink(&real, root.join("2026/12/10")).unwrap();

    assert_eq!(
        resolve(HarnessKind::Codex, &root, Some(CODEX_ID), &task),
        Err(ResolveError::NotFound)
    );
}

#[test]
fn a_non_numeric_codex_date_partition_is_not_searched() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    write(&root.join("latest"), &codex_name(CODEX_STAMP, CODEX_ID));

    assert_eq!(
        resolve(HarnessKind::Codex, &root, Some(CODEX_ID), &task),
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
        &pi_name(PI_STAMP, PI_ID),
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

fn search<'a>(layout: Layout, session_id: &'a str, budget: usize) -> Search<'a> {
    Search {
        layout,
        session_id,
        budget,
        incomplete: false,
        found: Vec::new(),
    }
}

#[test]
fn a_unique_candidate_from_an_incomplete_search_is_not_success() {
    // Simulate the cwd fast path finding one match and then stopping early.
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let dir = root.join(cwd_dir(Layout::Pi, &task));
    write(&dir, &pi_name(PI_STAMP, PI_ID));
    // A sibling guarantees the directory has more entries than the budget below.
    write(&dir, "sibling.jsonl");
    let opened = super::Dir::open_root(&dir).unwrap();

    // One entry of budget cannot examine the whole directory, whichever entry it sees.
    let mut search = search(Layout::Pi, PI_ID, 1);
    search.scan_dir(&opened);
    assert!(
        search.incomplete,
        "the budget stop must be recorded: {}",
        dir.display()
    );
    assert_eq!(
        search.finish(PI_ID),
        Err(ResolveError::Incomplete),
        "a unique candidate is never reported when the scope was not fully examined"
    );
}

#[test]
fn an_exhausted_budget_marks_the_search_incomplete() {
    let temp = tempfile::tempdir().unwrap();
    for index in 0..10 {
        write(temp.path(), &format!("file-{index}"));
    }
    let opened = super::Dir::open_root(temp.path()).unwrap();
    let mut search = search(Layout::Pi, PI_ID, 2);
    search.scan_dir(&opened);

    assert!(search.incomplete, "the budget stop must be recorded");
    assert_eq!(search.finish(PI_ID), Err(ResolveError::Incomplete));
}

#[test]
fn no_candidate_from_an_incomplete_search_is_incomplete_not_not_found() {
    let search = {
        let mut search = search(Layout::Pi, PI_ID, 0);
        search.incomplete = true;
        search
    };
    assert_eq!(search.finish(PI_ID), Err(ResolveError::Incomplete));
}

#[test]
fn a_completed_search_with_no_candidate_is_not_found() {
    let search = search(Layout::Pi, PI_ID, 10);
    assert_eq!(search.finish(PI_ID), Err(ResolveError::NotFound));
}

#[test]
fn an_inaccessible_cwd_directory_is_incomplete_not_not_found() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let dir = root.join(cwd_dir(Layout::Pi, &task));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();

    let result = resolve(HarnessKind::Pi, &root, Some(PI_ID), &task);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();

    match result {
        // An unreadable directory cannot be proven empty.
        Err(ResolveError::Incomplete) => {}
        // A privileged process could still enumerate it; then absence is honest.
        Err(ResolveError::NotFound) => {}
        other => panic!("an inaccessible directory must not be a plain miss: {other:?}"),
    }
}

/// Fixed vectors taken from real Session directories. They are independent of the helper
/// above, so a change to the encoding must update both the resolver and this evidence.
#[test]
fn the_cwd_encoding_matches_real_harness_directories() {
    let task =
        Path::new("/private/var/folders/2w/7v_r7qbs7lq5tn1vrzzb6z040000gn/T/.tmpKnMdSq/task");
    assert_eq!(
        super::cwd_directory(Layout::Pi, task).as_deref(),
        Some("--private-var-folders-2w-7v_r7qbs7lq5tn1vrzzb6z040000gn-T-.tmpKnMdSq-task--")
    );
    assert_eq!(
        super::cwd_directory(Layout::Claude, task).as_deref(),
        Some("-private-var-folders-2w-7v-r7qbs7lq5tn1vrzzb6z040000gn-T--tmpKnMdSq-task")
    );
}
