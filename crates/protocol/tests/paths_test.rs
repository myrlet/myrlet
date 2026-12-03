//! Fail-closed coverage for `MYRLET_HOME` resolution and managed-path checks.

use myrlet_protocol::{
    ensure_private_dir, verify_private_file, verify_sqlite_sidecars, write_private_file_atomic,
};
use myrlet_protocol::{MyrletHome, PathError, TaskId};
use std::fs;
use std::path::Path;

#[cfg(unix)]
use std::os::unix::fs::{symlink, PermissionsExt};

fn tempdir() -> tempfile::TempDir {
    tempfile::tempdir().expect("tempdir")
}

#[cfg(unix)]
fn mode_of(path: &Path) -> u32 {
    fs::symlink_metadata(path)
        .expect("metadata")
        .permissions()
        .mode()
        & 0o777
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("chmod");
}

#[test]
fn rejects_relative_traversal_and_non_directory_roots() {
    let dir = tempdir();
    let file = dir.path().join("file");
    fs::write(&file, b"x").expect("write file");
    assert!(matches!(
        MyrletHome::resolve(Some(Path::new(""))),
        Err(PathError::Empty)
    ));
    assert!(matches!(
        MyrletHome::resolve(Some(Path::new("relative/home"))),
        Err(PathError::RelativePath)
    ));
    let escape = dir.path().join("..").join("myrlet");
    assert!(matches!(
        MyrletHome::resolve(Some(&escape)),
        Err(PathError::ParentTraversal)
    ));
    assert!(matches!(
        MyrletHome::resolve(Some(&file)),
        Err(PathError::NotDirectory { path }) if path == file
    ));
    // An absent absolute root is legal: managed children are created on first use.
    assert!(MyrletHome::resolve(Some(&dir.path().join("fresh"))).is_ok());
}

#[test]
fn rejects_roots_inside_a_git_checkout() {
    let dir = tempdir();
    fs::create_dir(dir.path().join(".git")).expect("create .git");
    assert!(matches!(
        MyrletHome::resolve(Some(dir.path())),
        Err(PathError::InsideGitRepo)
    ));
    let nested = dir.path().join("state").join("myrlet");
    fs::create_dir_all(&nested).expect("create nested");
    assert!(matches!(
        MyrletHome::resolve(Some(&nested)),
        Err(PathError::InsideGitRepo)
    ));
}

#[test]
#[cfg(unix)]
fn rejects_symlinked_root_and_file() {
    let dir = tempdir();
    let real = dir.path().join("real");
    fs::create_dir(&real).expect("real dir");
    let root_link = dir.path().join("root-link");
    symlink(&real, &root_link).expect("symlink root");
    let root_err = MyrletHome::resolve(Some(&root_link));
    assert!(matches!(
        root_err,
        Err(PathError::Symlink { path }) if path == root_link
    ));
    let dangling = dir.path().join("dangling");
    symlink(dir.path().join("nowhere"), &dangling).expect("dangling symlink");
    assert!(matches!(
        MyrletHome::resolve(Some(&dangling)),
        Err(PathError::Symlink { path }) if path == dangling
    ));
    let private = dir.path().join("private");
    ensure_private_dir(&private).expect("private dir");
    let file = private.join("credentials.json");
    symlink(private.join("target"), &file).expect("symlink file");
    assert!(matches!(
        verify_private_file(&file),
        Err(PathError::Symlink { path }) if path == file
    ));
    assert!(matches!(
        write_private_file_atomic(&file, b"{}"),
        Err(PathError::Symlink { path }) if path == file
    ));
}

#[test]
#[cfg(unix)]
fn permissive_dir_and_file_fail_closed_without_chmod() {
    let dir = tempdir();
    let permissive_dir = dir.path().join("hub");
    fs::create_dir(&permissive_dir).expect("create dir");
    set_mode(&permissive_dir, 0o755);
    let dir_err = ensure_private_dir(&permissive_dir);
    assert!(matches!(
        dir_err,
        Err(PathError::PermissiveMode { mode: 0o755, .. })
    ));
    assert_eq!(
        mode_of(&permissive_dir),
        0o755,
        "must not rewrite operator dirs"
    );
    let private = dir.path().join("private");
    ensure_private_dir(&private).expect("private dir");
    let credentials = private.join("credentials.json");
    fs::write(&credentials, b"{}").expect("write file");
    set_mode(&credentials, 0o644);
    let verify_err = verify_private_file(&credentials);
    assert!(matches!(
        verify_err,
        Err(PathError::PermissiveMode { mode: 0o644, .. })
    ));
    let write_err = write_private_file_atomic(&credentials, b"{}");
    assert!(matches!(
        write_err,
        Err(PathError::PermissiveMode { mode: 0o644, .. })
    ));
    assert_eq!(
        mode_of(&credentials),
        0o644,
        "must not rewrite operator files"
    );
}

/// A concurrent creator may win the create race; both callers still succeed and the result is
/// verified as a private directory. (This was reproducible in CI: the Worker creates the Task
/// directory while a caller also calls `ensure_private_dir` on the same path.)
#[test]
#[cfg(unix)]
fn ensure_private_dir_tolerates_a_concurrent_creator() {
    use std::sync::{Arc, Barrier};

    let dir = tempdir();
    let managed = dir.path().join("worker").join("tasks").join("task_race");
    fs::create_dir_all(managed.parent().expect("parent")).expect("create parent");
    let barrier = Arc::new(Barrier::new(2));
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let path = managed.clone();
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                ensure_private_dir(&path)
            })
        })
        .collect();
    for handle in handles {
        handle
            .join()
            .expect("thread")
            .expect("a concurrent creator is tolerated");
    }
    assert_eq!(mode_of(&managed) & 0o077, 0, "the directory is owner-only");
}

#[test]
#[cfg(unix)]
fn creates_private_dir_and_writes_atomic_0600_files() {
    let dir = tempdir();
    let managed = dir.path().join("worker").join("state");
    fs::create_dir_all(managed.parent().expect("parent")).expect("create parent");
    ensure_private_dir(&managed).expect("create private dir");
    assert_eq!(mode_of(&managed) & 0o077, 0, "dir must be owner-only");
    ensure_private_dir(&managed).expect("existing private dir verifies");
    let progress = dir.path().join("progress");
    let target = progress.join("delivery.json");
    write_private_file_atomic(&target, b"{\"pct\":1}").expect("atomic write");
    assert_eq!(fs::read(&target).expect("read back"), b"{\"pct\":1}");
    assert_eq!(mode_of(&target), 0o600);
    write_private_file_atomic(&target, b"{\"pct\":2}").expect("atomic overwrite");
    assert_eq!(fs::read(&target).expect("read back"), b"{\"pct\":2}");
    assert_eq!(mode_of(&target), 0o600);
    let entries: Vec<_> = fs::read_dir(&progress)
        .expect("read_dir")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(
        entries,
        vec![std::ffi::OsString::from("delivery.json")],
        "no temp leftovers"
    );

    // SQLite sidecars: absent is fine, permissive `-wal` fails closed.
    let db = dir.path().join("hub.sqlite");
    fs::write(&db, b"").expect("write db");
    set_mode(&db, 0o600);
    verify_sqlite_sidecars(&db).expect("db without sidecars is fine");
    let wal = dir.path().join("hub.sqlite-wal");
    fs::write(&wal, b"").expect("write wal");
    set_mode(&wal, 0o644);
    assert!(matches!(
        verify_sqlite_sidecars(&db),
        Err(PathError::PermissiveMode { .. })
    ));
}

#[test]
#[cfg(unix)]
fn operator_root_may_be_shared_or_sticky_but_children_stay_private() {
    let dir = tempdir();
    let root = dir.path().join("shared-root");
    fs::create_dir(&root).expect("create root");
    set_mode(&root, 0o1777);

    let home = MyrletHome::resolve(Some(&root)).expect("a shared/sticky operator root is allowed");
    assert_eq!(mode_of(&root), 0o777, "the root mode is never rewritten");
    assert_ne!(
        fs::symlink_metadata(&root)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o1000,
        0,
        "the sticky bit remains set"
    );

    ensure_private_dir(&home.worker_dir()).expect("managed child is created privately");
    assert_eq!(mode_of(&home.worker_dir()), 0o700);
    assert_eq!(
        mode_of(&root),
        0o777,
        "managed children never widen the root"
    );
}

#[test]
fn layout_and_task_directory_paths_match_contract() {
    let dir = tempdir();
    let home = MyrletHome::resolve(Some(dir.path())).expect("resolve root");
    assert_eq!(home.root(), dir.path());
    let paths = [
        (home.hub_dir(), "hub"),
        (home.hub_config(), "hub/hub.yaml"),
        (home.hub_database(), "hub/hub.sqlite"),
        (home.hub_lock(), "hub/hub.lock"),
        (home.worker_dir(), "worker"),
        (home.worker_config(), "worker/worker.yaml"),
        (home.worker_credentials(), "worker/credentials.json"),
        (home.worker_lock(), "worker/worker.lock"),
        (home.worker_tasks_dir(), "worker/tasks"),
        (home.worker_control_socket(), "worker/control.sock"),
    ];
    for (actual, relative) in paths {
        assert_eq!(actual, dir.path().join(relative));
    }
    let task = TaskId::new("task_01-abc");
    assert_eq!(
        home.worker_task_dir(&task).expect("safe id"),
        dir.path().join("worker/tasks/task_01-abc")
    );
}

#[test]
fn structural_errors_name_the_offending_path() {
    let dir = tempdir();
    let file = dir.path().join("file");
    fs::write(&file, b"x").expect("write file");
    match ensure_private_dir(&file) {
        Err(PathError::NotDirectory { path }) => assert_eq!(path, file),
        other => panic!("a file must not be a directory, got {other:?}"),
    }

    let directory = dir.path().join("directory");
    fs::create_dir(&directory).expect("create directory");
    match verify_private_file(&directory) {
        Err(PathError::NotRegularFile { path }) => assert_eq!(path, directory),
        other => panic!("a directory must not be a regular file, got {other:?}"),
    }
}

#[test]
fn invalid_task_segments_carry_the_attempted_path() {
    let dir = tempdir();
    let home = MyrletHome::resolve(Some(dir.path())).expect("resolve root");
    for raw in ["..", ".", "a/b", "", "a b", "é"] {
        let attempted = home.worker_tasks_dir().join(raw);
        match home.worker_task_dir(&TaskId::new(raw)) {
            Err(PathError::InvalidSegment { path }) => assert_eq!(path, attempted),
            other => panic!("{raw:?} must be an invalid segment, got {other:?}"),
        }
    }
}

#[test]
fn a_missing_parent_directory_is_an_io_error_not_a_structure_error() {
    let dir = tempdir();
    let target = dir.path().join("absent").join("parent").join("result.md");
    match write_private_file_atomic(&target, b"{}") {
        Err(PathError::Io { path, source }) => {
            assert_eq!(path, target.parent().expect("parent"));
            assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
        }
        other => panic!("a missing parent must be an I/O error, got {other:?}"),
    }
}
