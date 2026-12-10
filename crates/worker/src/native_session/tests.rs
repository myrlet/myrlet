//! Resolver regressions: strict layouts and attribution, bounded enumeration and
//! completeness, DT_UNKNOWN handling, and unsafe-path rejection. Fixtures use the verified
//! directory and filename conventions; no record is ever read, so a fixture can be empty.

use std::path::{Path, PathBuf};

use super::dir::{Dir, OpenFileError, OpenedFile};
use super::search::{cwd_directory, Search, MAX_ENTRIES};
use super::{resolve, ResolveError, SessionIoError};
use crate::harness::{HarnessKind, Layout};

const PI_ID: &str = "01a25bc1-5289-7282-9c87-d045a208186b";
const CODEX_ID: &str = "01a25bc2-3ab3-78c3-b0fb-49324449d960";
const CLAUDE_ID: &str = "3fb29c77-5f95-4947-be45-a27e011ed77c";

const PI_STAMP: &str = "2026-12-09T17-02-05-961Z";
const CODEX_STAMP: &str = "2026-12-10T01-03-06";

fn write(dir: &Path, name: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, b"").unwrap();
    path
}

/// A path with symlinked prefixes resolved, so `/var` and `/private/var` compare equal.
fn canonical(path: &Path) -> PathBuf {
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

fn open(dir: &Path) -> Dir {
    Dir::open_root(dir).unwrap()
}

/// A search with an explicit budget, for the bounded-work matrix.
fn search<'a>(layout: Layout, id: &'a str, budget: usize) -> Search<'a> {
    let mut search = Search::new(layout, id);
    search.budget = budget;
    search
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
        &root.join(cwd_directory(Layout::Claude, &task).unwrap()),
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
        &root.join(cwd_directory(Layout::Pi, &task_a).unwrap()),
        &pi_name(PI_STAMP, PI_ID),
    );
    let b = write(
        &root.join(cwd_directory(Layout::Pi, &task_b).unwrap()),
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
    let dir = root.join(cwd_directory(Layout::Pi, &task).unwrap());
    write(&dir, "2026-12-01T00-00-00-000Z_other-session.jsonl");
    write(&dir, "2026-11-01T00-00-00-000Z_manual.jsonl");
    write(&dir, &format!("backup_{PI_ID}.jsonl"));
    write(&dir, &format!("2026-12-09T17-02-05-961Z_{PI_ID}.jsonl.bak"));
    let mine = write(&dir, &pi_name(PI_STAMP, PI_ID));

    let resolved = resolve(HarnessKind::Pi, &root, Some(PI_ID), &task).unwrap();

    assert_eq!(canonical(&resolved.path), canonical(&mine));
}

#[test]
fn a_matching_file_outside_the_cwd_directory_is_not_authoritative() {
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
    let dir = root.join(cwd_directory(Layout::Pi, &task).unwrap());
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
    let dir = root.join(cwd_directory(Layout::Pi, &task).unwrap());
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
    let dir = root.join(cwd_directory(Layout::Pi, &task).unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink(&real, dir.join(pi_name(PI_STAMP, PI_ID))).unwrap();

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
    std::os::unix::fs::symlink(&real, root.join(cwd_directory(Layout::Pi, &task).unwrap()))
        .unwrap();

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
        &root.join(cwd_directory(Layout::Pi, &task).unwrap()),
        &pi_name(PI_STAMP, PI_ID),
    );
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();

    let result = resolve(HarnessKind::Pi, &root, Some(PI_ID), &task);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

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
    let dir = root.join(cwd_directory(Layout::Claude, &task).unwrap());
    std::fs::create_dir_all(dir.join(format!("{CLAUDE_ID}.jsonl"))).unwrap();

    assert_eq!(
        resolve(HarnessKind::Claude, &root, Some(CLAUDE_ID), &task),
        Err(ResolveError::NotFound)
    );
}

#[test]
fn an_inaccessible_cwd_directory_is_incomplete_not_not_found() {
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
        // An unreadable directory cannot be proven empty.
        Err(ResolveError::Incomplete) => {}
        // A privileged process could still enumerate it; then absence is honest.
        Err(ResolveError::NotFound) => {}
        other => panic!("an inaccessible directory must not be a plain miss: {other:?}"),
    }
}

/// Fixed vectors taken from real Session directories. They are independent of the search
/// helper, so a change to the encoding must update both the resolver and this evidence.
#[test]
fn the_cwd_encoding_matches_real_harness_directories() {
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
// Deterministic bounded-work and completeness matrix.
// ---------------------------------------------------------------------------

/// Scan `dir` with `budget` and report the outcome, entries read, and completeness.
fn scan(
    dir: &Path,
    layout: Layout,
    id: &str,
    budget: usize,
) -> (Result<(), ResolveError>, usize, bool) {
    let opened = open(dir);
    let mut search = search(layout, id, budget);
    search.scan_dir(&opened);
    let examined = search.examined;
    let incomplete = search.incomplete;
    let outcome = search.finish().map(|_| ());
    (outcome, examined, incomplete)
}

#[test]
fn zero_candidates_with_a_complete_search_is_not_found() {
    let temp = tempfile::tempdir().unwrap();
    let (outcome, examined, incomplete) = scan(temp.path(), Layout::Pi, PI_ID, 100);
    assert!(!incomplete);
    assert_eq!(examined, 0);
    assert_eq!(outcome, Err(ResolveError::NotFound));
}

#[test]
fn zero_candidates_with_an_incomplete_search_is_incomplete() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), "sibling");
    let (outcome, examined, incomplete) = scan(temp.path(), Layout::Pi, PI_ID, 0);
    assert!(incomplete);
    assert_eq!(examined, 1, "one lookahead read only");
    assert_eq!(outcome, Err(ResolveError::Incomplete));
}

#[test]
fn one_candidate_with_a_complete_search_resolves() {
    let temp = tempfile::tempdir().unwrap();
    let path = write(temp.path(), &pi_name(PI_STAMP, PI_ID));
    let opened = open(temp.path());
    let mut search = search(Layout::Pi, PI_ID, 100);
    search.scan_dir(&opened);
    let resolved = search.finish().expect("resolve");
    assert_eq!(canonical(&resolved.path), canonical(&path));
}

#[test]
fn one_candidate_with_an_incomplete_search_is_incomplete() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &pi_name(PI_STAMP, PI_ID));
    write(temp.path(), "sibling");
    let (outcome, examined, incomplete) = scan(temp.path(), Layout::Pi, PI_ID, 1);
    assert!(incomplete);
    assert_eq!(examined, 2, "one budgeted entry plus one lookahead");
    assert_eq!(outcome, Err(ResolveError::Incomplete));
}

#[test]
fn two_proven_candidates_with_an_incomplete_search_are_ambiguous() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &pi_name("2026-12-09T17-02-05-961Z", PI_ID));
    write(temp.path(), &pi_name("2026-12-09T17-02-05-962Z", PI_ID));
    let opened = open(temp.path());
    let mut search = search(Layout::Pi, PI_ID, 100);
    search.scan_dir(&opened);
    search.incomplete = true;
    assert_eq!(search.examined, 2, "ambiguity stops after the second entry");
    assert_eq!(search.finish(), Err(ResolveError::Ambiguous));
}

#[test]
fn an_unreadable_candidate_with_an_incomplete_search_is_incomplete() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let file = write(temp.path(), &pi_name(PI_STAMP, PI_ID));
    write(temp.path(), "sibling");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    let (outcome, _, incomplete) = scan(temp.path(), Layout::Pi, PI_ID, 1);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();

    // Incomplete takes precedence over a single unreadable candidate (and over success when
    // the process is privileged enough to read it).
    assert!(incomplete);
    assert_eq!(outcome, Err(ResolveError::Incomplete));
}

#[test]
fn the_exact_budget_completes_and_one_entry_over_is_incomplete() {
    let temp = tempfile::tempdir().unwrap();
    for index in 0..3 {
        write(temp.path(), &format!("file-{index}"));
    }

    let (outcome, examined, incomplete) = scan(temp.path(), Layout::Pi, PI_ID, 3);
    assert!(!incomplete, "three entries fit exactly");
    assert_eq!(
        examined, 3,
        "three budgeted entries; the lookahead is exhausted"
    );
    assert_eq!(outcome, Err(ResolveError::NotFound));

    let (outcome, examined, incomplete) = scan(temp.path(), Layout::Pi, PI_ID, 2);
    assert!(incomplete, "two entries cannot cover three");
    assert_eq!(
        examined, 3,
        "two budgeted entries plus one lookahead that still had an entry"
    );
    assert_eq!(outcome, Err(ResolveError::Incomplete));
}

#[test]
fn enumeration_itself_is_bounded_not_just_matching() {
    let temp = tempfile::tempdir().unwrap();
    for index in 0..100 {
        write(temp.path(), &format!("file-{index}"));
    }
    let (outcome, examined, incomplete) = scan(temp.path(), Layout::Pi, PI_ID, 3);
    assert!(incomplete);
    assert_eq!(
        examined, 4,
        "budget plus one lookahead, never all 100 entries"
    );
    assert_eq!(outcome, Err(ResolveError::Incomplete));
}

#[test]
fn budget_exhaustion_across_codex_date_partitions_is_incomplete() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("sessions");
    write(&root.join("2026/12/10"), &codex_name(CODEX_STAMP, CODEX_ID));
    let opened = open(&root);

    // One entry of budget reaches the year partition but not the month below it.
    let mut search = search(Layout::Codex, CODEX_ID, 1);
    search.scan_codex(&opened);
    let examined = search.examined;
    assert_eq!(search.finish(), Err(ResolveError::Incomplete));
    assert!(examined <= 4, "examined {examined} entries");
}

#[test]
fn the_default_budget_is_the_fixed_constant() {
    assert_eq!(Search::new(Layout::Pi, PI_ID).budget, 20_000);
    assert_eq!(MAX_ENTRIES, 20_000);
}

#[test]
fn ambiguity_terminates_enumeration_early() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &pi_name("2026-12-09T17-02-05-961Z", PI_ID));
    write(temp.path(), &pi_name("2026-12-09T17-02-05-962Z", PI_ID));
    let (outcome, examined, incomplete) = scan(temp.path(), Layout::Pi, PI_ID, 100);
    assert!(!incomplete);
    assert_eq!(examined, 2);
    assert_eq!(outcome, Err(ResolveError::Ambiguous));
}

// ---------------------------------------------------------------------------
// DT_UNKNOWN: enumeration may only say "not obviously a directory or symlink", so the
// no-follow open must classify the entry. `consider` is that exact path.
// ---------------------------------------------------------------------------

fn considered(dir: &Path, name: &str) -> (Result<(), ResolveError>, bool) {
    let opened = open(dir);
    let mut search = search(Layout::Pi, PI_ID, 100);
    search.consider(&opened, name);
    let incomplete = search.incomplete;
    (search.finish().map(|_| ()), incomplete)
}

#[test]
fn an_unknown_type_that_is_a_regular_file_is_a_candidate() {
    let temp = tempfile::tempdir().unwrap();
    let path = write(temp.path(), &pi_name(PI_STAMP, PI_ID));
    let opened = open(temp.path());
    let mut search = search(Layout::Pi, PI_ID, 100);
    search.consider(&opened, &pi_name(PI_STAMP, PI_ID));
    let resolved = search.finish().expect("resolve");
    assert_eq!(canonical(&resolved.path), canonical(&path));
}

#[test]
fn an_unknown_type_that_is_a_directory_is_not_a_candidate() {
    let temp = tempfile::tempdir().unwrap();
    let name = pi_name(PI_STAMP, PI_ID);
    std::fs::create_dir_all(temp.path().join(&name)).unwrap();
    assert_eq!(
        considered(temp.path(), &name),
        (Err(ResolveError::NotFound), false)
    );
}

#[test]
fn an_unknown_type_that_is_a_symlink_is_not_a_candidate() {
    let temp = tempfile::tempdir().unwrap();
    let real = write(&temp.path().join("outside"), "real.jsonl");
    let name = pi_name(PI_STAMP, PI_ID);
    std::os::unix::fs::symlink(&real, temp.path().join(&name)).unwrap();
    assert_eq!(
        considered(temp.path(), &name),
        (Err(ResolveError::NotFound), false)
    );
}

#[test]
fn an_unknown_type_that_vanished_marks_the_search_incomplete() {
    let temp = tempfile::tempdir().unwrap();
    let name = pi_name(PI_STAMP, PI_ID);
    assert_eq!(
        considered(temp.path(), &name),
        (Err(ResolveError::Incomplete), true)
    );
}

#[test]
fn an_unknown_type_that_is_unreadable_is_reported() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let name = pi_name(PI_STAMP, PI_ID);
    let path = write(temp.path(), &name);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    let opened = open(temp.path());
    let mut search = search(Layout::Pi, PI_ID, 100);
    search.consider(&opened, &name);
    let outcome = search.finish();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

    match outcome {
        Err(ResolveError::NotReadable(SessionIoError::PermissionDenied)) => {}
        // A privileged process reads it; then it is a normal candidate.
        Ok(_) => {}
        other => panic!("unexpected: {other:?}"),
    }
}

#[test]
fn the_safe_open_classifies_entry_kinds_without_following() {
    let temp = tempfile::tempdir().unwrap();
    let dir = open(temp.path());

    let file = write(temp.path(), "file");
    assert_eq!(
        dir.open_file(file.file_name().unwrap()),
        Ok(OpenedFile::Regular)
    );

    std::fs::create_dir(temp.path().join("dir")).unwrap();
    assert_eq!(
        dir.open_file(std::ffi::OsStr::new("dir")),
        Ok(OpenedFile::NotRegular)
    );

    std::os::unix::fs::symlink(&file, temp.path().join("link")).unwrap();
    assert_eq!(
        dir.open_file(std::ffi::OsStr::new("link")),
        Ok(OpenedFile::NotRegular)
    );

    assert_eq!(
        dir.open_file(std::ffi::OsStr::new("missing")),
        Err(OpenFileError::Vanished)
    );
}
