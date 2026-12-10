//! Resolver regressions: strict attribution, bounded enumeration, outcome precedence, and
//! unsafe-path rejection. Fixtures use the verified directory and filename conventions; no
//! record is ever read, so a fixture can be empty.

use std::path::{Path, PathBuf};

use super::dir::{Dir, Opened};
use super::search::{cwd_directory, Search, MAX_ENTRIES};
use super::{resolve, ResolveError, SessionIoError};
use crate::harness::{HarnessKind, Layout};

const PI_ID: &str = "01a25bc1-5289-7282-9c87-d045a208186b";
const CODEX_ID: &str = "01a25bc2-3ab3-78c3-b0fb-49324449d960";
const CLAUDE_ID: &str = "3fb29c77-5f95-4947-be45-a27e011ed77c";
const PI_STAMP: &str = "2026-12-09T17-02-05-961Z";
const CODEX_STAMP: &str = "2026-12-10T01-03-06";

/// Write one empty fixture and return its canonical path (macOS `/var` is a symlink).
fn write(dir: &Path, name: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, b"").unwrap();
    path.canonicalize().unwrap()
}

fn task_dir(root: &Path) -> PathBuf {
    let dir = root.join("task");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn pi_name(stamp: &str, id: &str) -> String {
    format!("{stamp}_{id}.jsonl")
}

fn codex_name(stamp: &str, id: &str) -> String {
    format!("rollout-{stamp}-{id}.jsonl")
}

/// A resolution with an explicit budget, for the bounded-work matrix.
fn with_budget(
    layout: Layout,
    root: &Path,
    task: &Path,
    id: &str,
    budget: usize,
) -> Result<PathBuf, ResolveError> {
    let root = Dir::open_root(root).unwrap();
    let mut search = Search::new(layout, id);
    search.budget = budget;
    search.run(&root, task)
}

#[test]
fn a_pi_session_resolves_from_its_cwd_directory() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let path = write(
        &root.join(cwd_directory(Layout::Pi, &task).unwrap()),
        &pi_name(PI_STAMP, PI_ID),
    );

    assert_eq!(
        resolve(HarnessKind::Pi, &root, Some(PI_ID), &task).unwrap(),
        path
    );
}

#[test]
fn a_claude_session_resolves_by_its_exact_filename() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("projects");
    let path = write(
        &root.join(cwd_directory(Layout::Claude, &task).unwrap()),
        &format!("{CLAUDE_ID}.jsonl"),
    );

    assert_eq!(
        resolve(HarnessKind::Claude, &root, Some(CLAUDE_ID), &task).unwrap(),
        path
    );
}

#[test]
fn a_codex_rollout_resolves_under_its_date_partition() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("sessions");
    let path = write(&root.join("2026/12/10"), &codex_name(CODEX_STAMP, CODEX_ID));

    assert_eq!(
        resolve(HarnessKind::Codex, &root, Some(CODEX_ID), temp.path()).unwrap(),
        path
    );
}

#[test]
fn concurrent_tasks_resolve_their_own_files() {
    let temp = tempfile::tempdir().unwrap();
    let task_a = temp.path().join("task-a");
    let task_b = temp.path().join("task-b");
    std::fs::create_dir(&task_a).unwrap();
    std::fs::create_dir(&task_b).unwrap();
    let root = temp.path().join("sessions");
    let a = write(
        &root.join(cwd_directory(Layout::Pi, &task_a).unwrap()),
        &pi_name(PI_STAMP, PI_ID),
    );
    let b = write(
        &root.join(cwd_directory(Layout::Pi, &task_b).unwrap()),
        &pi_name("2026-12-09T18-00-00-000Z", CODEX_ID),
    );

    assert_eq!(
        resolve(HarnessKind::Pi, &root, Some(PI_ID), &task_a).unwrap(),
        a
    );
    assert_eq!(
        resolve(HarnessKind::Pi, &root, Some(CODEX_ID), &task_b).unwrap(),
        b
    );
}

#[test]
fn unrelated_backup_and_malformed_pi_names_are_not_sessions() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let dir = root.join(cwd_directory(Layout::Pi, &task).unwrap());
    write(&dir, "2026-12-01T00-00-00-000Z_other.jsonl");
    write(&dir, &format!("backup_{PI_ID}.jsonl"));
    write(&dir, &format!("2026-12-09T17-02-05-961Z-{PI_ID}.jsonl"));
    write(&dir, &format!("x_{PI_STAMP}_{PI_ID}.jsonl"));
    let mine = write(&dir, &pi_name(PI_STAMP, PI_ID));

    assert_eq!(
        resolve(HarnessKind::Pi, &root, Some(PI_ID), &task).unwrap(),
        mine
    );
}

#[test]
fn malformed_codex_rollout_names_are_not_sessions() {
    let temp = tempfile::tempdir().unwrap();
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
    let mine = write(&day, &codex_name(CODEX_STAMP, CODEX_ID));

    assert_eq!(
        resolve(HarnessKind::Codex, &root, Some(CODEX_ID), temp.path()).unwrap(),
        mine
    );
}

#[test]
fn a_matching_file_outside_the_cwd_directory_is_not_authoritative() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    write(&root.join("other-project"), &pi_name(PI_STAMP, PI_ID));

    assert_eq!(
        resolve(HarnessKind::Pi, &root, Some(PI_ID), &task),
        Err(ResolveError::NotFound)
    );
}

#[test]
fn missing_or_non_directory_roots_are_unavailable() {
    let temp = tempfile::tempdir().unwrap();
    let missing = temp.path().join("missing");
    assert_eq!(
        resolve(HarnessKind::Pi, &missing, Some(PI_ID), temp.path()),
        Err(ResolveError::RootUnavailable)
    );
    let file = write(temp.path(), "not-a-dir");
    assert_eq!(
        resolve(HarnessKind::Pi, &file, Some(PI_ID), temp.path()),
        Err(ResolveError::RootUnavailable)
    );
}

#[test]
fn an_absent_id_or_file_is_explicit() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("sessions");
    std::fs::create_dir_all(&root).unwrap();
    assert_eq!(
        resolve(HarnessKind::Pi, &root, None, temp.path()),
        Err(ResolveError::NoSessionId)
    );
    assert_eq!(
        resolve(HarnessKind::Pi, &root, Some(PI_ID), temp.path()),
        Err(ResolveError::NotFound)
    );
}

#[test]
fn a_traversing_id_is_refused_before_any_search() {
    let temp = tempfile::tempdir().unwrap();
    for id in ["../escape", "a/b", "..", "", "x".repeat(129).as_str()] {
        assert_eq!(
            resolve(HarnessKind::Pi, temp.path(), Some(id), temp.path()),
            Err(ResolveError::UnsafeSessionId),
            "id {id:?}"
        );
    }
}

#[test]
fn two_matching_files_are_ambiguous() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let dir = root.join(cwd_directory(Layout::Pi, &task).unwrap());
    write(&dir, &pi_name("2026-12-09T17-02-05-961Z", PI_ID));
    write(&dir, &pi_name("2026-12-09T17-02-05-962Z", PI_ID));

    assert_eq!(
        resolve(HarnessKind::Pi, &root, Some(PI_ID), &task),
        Err(ResolveError::Ambiguous)
    );
}

#[test]
fn symlinked_files_and_directories_are_never_sessions() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let dir = root.join(cwd_directory(Layout::Pi, &task).unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    let real = write(&temp.path().join("outside"), "real.jsonl");
    std::os::unix::fs::symlink(&real, dir.join(pi_name(PI_STAMP, PI_ID))).unwrap();
    assert_eq!(
        resolve(HarnessKind::Pi, &root, Some(PI_ID), &task),
        Err(ResolveError::NotFound)
    );

    // A symlinked cwd directory is not followed either.
    let root = temp.path().join("sessions-2");
    std::fs::create_dir_all(&root).unwrap();
    std::os::unix::fs::symlink(&real, root.join(cwd_directory(Layout::Pi, &task).unwrap()))
        .unwrap();
    assert_eq!(
        resolve(HarnessKind::Pi, &root, Some(PI_ID), &task),
        Err(ResolveError::NotFound)
    );

    // Nor is a symlinked Codex date directory.
    let root = temp.path().join("sessions-3");
    std::fs::create_dir_all(root.join("2026/12")).unwrap();
    std::os::unix::fs::symlink(&real, root.join("2026/12/10")).unwrap();
    assert_eq!(
        resolve(HarnessKind::Codex, &root, Some(CODEX_ID), temp.path()),
        Err(ResolveError::NotFound)
    );
}

#[test]
fn a_non_numeric_codex_partition_is_ignored() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("sessions");
    write(&root.join("latest"), &codex_name(CODEX_STAMP, CODEX_ID));
    assert_eq!(
        resolve(HarnessKind::Codex, &root, Some(CODEX_ID), temp.path()),
        Err(ResolveError::NotFound)
    );
}

#[test]
fn an_unreadable_session_reports_a_reason() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let path = write(
        &root.join(cwd_directory(Layout::Pi, &task).unwrap()),
        &pi_name(PI_STAMP, PI_ID),
    );
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    let result = resolve(HarnessKind::Pi, &root, Some(PI_ID), &task);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

    match result {
        Err(ResolveError::NotReadable(SessionIoError::PermissionDenied)) => {}
        // A privileged process can still read it.
        Ok(resolved) => assert_eq!(resolved, path),
        other => panic!("unexpected: {other:?}"),
    }
}

#[test]
fn a_directory_named_like_a_claude_session_is_not_a_session() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("projects");
    let dir = root.join(cwd_directory(Layout::Claude, &task).unwrap());
    std::fs::create_dir_all(dir.join(format!("{CLAUDE_ID}.jsonl"))).unwrap();
    assert_eq!(
        resolve(HarnessKind::Claude, &root, Some(CLAUDE_ID), &task),
        Err(ResolveError::NotFound)
    );
}

#[test]
fn an_inaccessible_cwd_directory_is_incomplete() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let dir = root.join(cwd_directory(Layout::Pi, &task).unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();
    let result = resolve(HarnessKind::Pi, &root, Some(PI_ID), &task);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();

    match result {
        Err(ResolveError::Incomplete) => {}
        // A privileged process can still enumerate it; then absence is honest.
        Err(ResolveError::NotFound) => {}
        other => panic!("an inaccessible directory must not be a plain miss: {other:?}"),
    }
}

/// Fixed vectors from real Session directories, independent of the search helper.
#[test]
fn the_cwd_encoding_matches_real_paths() {
    let task =
        Path::new("/private/var/folders/2w/7v_r7qbs7lq5tn1vrzzb6z040000gn/T/.tmpKnMdSq/task");
    assert_eq!(
        cwd_directory(Layout::Pi, task).as_deref(),
        Some("--private-var-folders-2w-7v_r7qbs7lq5tn1vrzzb6z040000gn-T-.tmpKnMdSq-task--")
    );
    assert_eq!(
        cwd_directory(Layout::Claude, task).as_deref(),
        Some("-private-var-folders-2w-7v-r7qbs7lq5tn1vrzzb6z040000gn-T--tmpKnMdSq-task")
    );
}

// ---------------------------------------------------------------------------
// Bounded-work and completeness matrix (no sleeps, no enumeration-order reliance).
// ---------------------------------------------------------------------------

#[test]
fn zero_candidates_complete_is_not_found_and_incomplete_is_incomplete() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let dir = root.join(cwd_directory(Layout::Pi, &task).unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    assert_eq!(
        with_budget(Layout::Pi, &root, &task, PI_ID, 100),
        Err(ResolveError::NotFound)
    );

    write(&dir, "sibling");
    assert_eq!(
        with_budget(Layout::Pi, &root, &task, PI_ID, 0),
        Err(ResolveError::Incomplete)
    );
}

#[test]
fn one_candidate_complete_resolves_and_incomplete_is_incomplete() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let dir = root.join(cwd_directory(Layout::Pi, &task).unwrap());
    let path = write(&dir, &pi_name(PI_STAMP, PI_ID));
    assert_eq!(with_budget(Layout::Pi, &root, &task, PI_ID, 100), Ok(path));

    write(&dir, "sibling");
    assert_eq!(
        with_budget(Layout::Pi, &root, &task, PI_ID, 1),
        Err(ResolveError::Incomplete)
    );
}

#[test]
fn bounded_enumeration_does_not_prove_ambiguity() {
    // Two matching files, but only one entry fits the budget. An unbounded enumeration would
    // find both and report Ambiguous; a bounded one cannot prove it and reports Incomplete.
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let dir = root.join(cwd_directory(Layout::Pi, &task).unwrap());
    write(&dir, &pi_name("2026-12-09T17-02-05-961Z", PI_ID));
    write(&dir, &pi_name("2026-12-09T17-02-05-962Z", PI_ID));

    assert_eq!(
        with_budget(Layout::Pi, &root, &task, PI_ID, 1),
        Err(ResolveError::Incomplete)
    );
}

#[test]
fn the_exact_budget_completes_and_one_entry_over_is_incomplete() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let dir = root.join(cwd_directory(Layout::Pi, &task).unwrap());
    for index in 0..3 {
        write(&dir, &format!("file-{index}"));
    }

    assert_eq!(
        with_budget(Layout::Pi, &root, &task, PI_ID, 3),
        Err(ResolveError::NotFound)
    );
    assert_eq!(
        with_budget(Layout::Pi, &root, &task, PI_ID, 2),
        Err(ResolveError::Incomplete)
    );
}

#[test]
fn codex_budget_exhaustion_is_incomplete() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("sessions");
    write(&root.join("2026/12/10"), &codex_name(CODEX_STAMP, CODEX_ID));
    assert_eq!(
        with_budget(Layout::Codex, &root, temp.path(), CODEX_ID, 1),
        Err(ResolveError::Incomplete)
    );
}

#[test]
fn the_default_budget_is_the_fixed_constant() {
    assert_eq!(Search::new(Layout::Pi, PI_ID).budget, MAX_ENTRIES);
    assert_eq!(MAX_ENTRIES, 20_000);
}

#[test]
fn the_safe_open_classifies_candidates_without_following() {
    let temp = tempfile::tempdir().unwrap();
    let dir = Dir::open_root(temp.path()).unwrap();
    let file = write(temp.path(), "file");
    assert_eq!(
        dir.open_file(file.file_name().unwrap()),
        Ok(Opened::Regular)
    );
    std::fs::create_dir(temp.path().join("dir")).unwrap();
    assert_eq!(
        dir.open_file(std::ffi::OsStr::new("dir")),
        Ok(Opened::NotRegular)
    );
    std::os::unix::fs::symlink(&file, temp.path().join("link")).unwrap();
    assert_eq!(
        dir.open_file(std::ffi::OsStr::new("link")),
        Ok(Opened::NotRegular)
    );
    assert_eq!(
        dir.open_file(std::ffi::OsStr::new("missing")),
        Ok(Opened::Missing)
    );
}

#[test]
fn a_matching_unix_socket_is_never_an_unreadable_candidate() {
    // A socket named like a Pi Session used to fail its open and be counted as an unreadable
    // candidate, which could produce false ambiguity next to a real file. The type is now
    // established before any open, so it is simply not a Session.
    let temp = tempfile::tempdir().unwrap();
    let dir = Dir::open_root(temp.path()).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(temp.path().join("sock")).unwrap();
    assert_eq!(
        dir.open_file(std::ffi::OsStr::new("sock")),
        Ok(Opened::NotRegular)
    );
    drop(listener);
}

#[test]
fn an_absent_direct_claude_lookup_is_not_found() {
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("projects");
    // The cwd directory exists, so the search is complete; only the exact file is absent.
    std::fs::create_dir_all(root.join(cwd_directory(Layout::Claude, &task).unwrap())).unwrap();
    assert_eq!(
        resolve(HarnessKind::Claude, &root, Some(CLAUDE_ID), &task),
        Err(ResolveError::NotFound)
    );
}

#[test]
fn an_enumerated_candidate_that_vanishes_is_incomplete() {
    // A name returned by enumeration proves the entry existed, so its later absence leaves
    // uniqueness unproven rather than reporting a plain miss.
    let temp = tempfile::tempdir().unwrap();
    let dir = Dir::open_root(temp.path()).unwrap();
    let mut search = Search::new(Layout::Pi, PI_ID);
    assert_eq!(
        dir.open_file(std::ffi::OsStr::new("gone")),
        Ok(Opened::Missing)
    );
    search.consider(&dir, "gone", true);
    assert_eq!(search.finish(), Err(ResolveError::Incomplete));
}

#[test]
fn a_vanished_direct_lookup_is_a_completed_negative() {
    let temp = tempfile::tempdir().unwrap();
    let dir = Dir::open_root(temp.path()).unwrap();
    let mut search = Search::new(Layout::Claude, CLAUDE_ID);
    search.consider(&dir, "gone.jsonl", false);
    assert_eq!(search.finish(), Err(ResolveError::NotFound));
}

#[test]
fn a_non_regular_matching_entry_does_not_create_false_ambiguity() {
    // One real Session file plus a directory that matches the same strict name: the real
    // file resolves rather than the search reporting ambiguity over a non-regular entry.
    let temp = tempfile::tempdir().unwrap();
    let task = task_dir(temp.path());
    let root = temp.path().join("sessions");
    let dir = root.join(cwd_directory(Layout::Pi, &task).unwrap());
    let mine = write(&dir, &pi_name(PI_STAMP, PI_ID));
    std::fs::create_dir(dir.join(pi_name("2026-12-09T17-02-05-962Z", PI_ID))).unwrap();
    assert_eq!(
        resolve(HarnessKind::Pi, &root, Some(PI_ID), &task).unwrap(),
        mine
    );
}
