//! Exclusive single-instance lock behavior (`storage.md#single-instance-locks`).

use std::fs;

use myrlet_protocol::lock::LockError;
use myrlet_protocol::paths::ensure_private_dir;
use myrlet_protocol::{InstanceLock, MyrletHome};

#[cfg(unix)]
use std::os::unix::fs::{symlink, PermissionsExt};

fn home() -> (tempfile::TempDir, MyrletHome) {
    let directory = tempfile::tempdir().expect("tempdir");
    let home = MyrletHome::resolve(Some(directory.path())).expect("resolve root");
    (directory, home)
}

#[test]
fn second_acquire_fails_closed_naming_the_holder_pid() {
    let (directory, home) = home();
    let path = home.hub_lock();
    let holder = InstanceLock::acquire(&path).expect("first acquire");

    let recorded = fs::read_to_string(&path).expect("lock file is readable");
    assert_eq!(recorded.trim(), std::process::id().to_string());

    match InstanceLock::acquire(&path) {
        Err(LockError::HeldBy {
            path: reported,
            pid,
        }) => {
            assert_eq!(reported, path);
            assert_eq!(pid, std::process::id(), "the holder PID is named");
        }
        other => panic!("a held lock must fail closed: {other:?}"),
    }

    // The kernel releases it on drop, so a fresh acquire succeeds without cleanup.
    drop(holder);
    InstanceLock::acquire(&path).expect("acquire after the holder released");
    drop(directory);
}

#[test]
#[cfg(unix)]
fn lock_file_is_private_and_never_adopts_a_symlink() {
    let (directory, home) = home();
    let path = home.worker_lock();
    let holder = InstanceLock::acquire(&path).expect("acquire creates the lock");
    let mode = fs::symlink_metadata(&path)
        .expect("metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    drop(holder);
    fs::remove_file(&path).expect("remove lock file");

    let target = directory.path().join("target");
    fs::write(&target, b"").expect("write target");
    symlink(&target, &path).expect("symlink lock path");
    assert!(matches!(
        InstanceLock::acquire(&path),
        Err(LockError::Path(myrlet_protocol::PathError::Symlink {
            path: rejected
        })) if rejected == path
    ));
}

#[test]
#[cfg(unix)]
fn permissive_lock_file_fails_closed() {
    let (_directory, home) = home();
    let path = home.worker_lock();
    ensure_private_dir(path.parent().expect("parent")).expect("private dir");
    fs::write(&path, b"").expect("write lock file");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).expect("chmod");
    assert!(matches!(
        InstanceLock::acquire(&path),
        Err(LockError::Path(
            myrlet_protocol::PathError::PermissiveMode { .. }
        ))
    ));
}

#[test]
#[cfg(unix)]
fn a_stale_lock_file_does_not_block_a_new_holder() {
    use std::os::unix::fs::OpenOptionsExt;

    let (_directory, home) = home();
    let path = home.hub_lock();
    ensure_private_dir(path.parent().expect("parent")).expect("private dir");
    // A crashed holder leaves the file (and its PID) behind; without a kernel lock it
    // must not reserve the path, so a new process starts immediately.
    let mut stale = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .expect("stale lock file");
    std::io::Write::write_all(&mut stale, b"1\n").expect("stale PID");
    drop(stale);
    let holder = InstanceLock::acquire(&path).expect("stale file is not held");
    let recorded = fs::read_to_string(&path).expect("read lock file");
    assert_eq!(recorded.trim(), std::process::id().to_string());
    drop(holder);
}
