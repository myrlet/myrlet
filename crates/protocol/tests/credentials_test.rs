//! Fail-closed loading of the shared Worker credential document (`authorization.md`).

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};

use protocol::ensure_private_dir;
use protocol::PathError;
use protocol::{load_worker_credentials, CredentialsError};

fn private_parent(root: &Path) -> PathBuf {
    let parent = root.join("worker");
    ensure_private_dir(&parent).expect("private parent");
    parent
}

fn write_credentials(path: &Path, mode: u32) {
    fs::write(
        path,
        r#"{"hubOrigin":"https://example.test","credentials":{"workerId":"0000000000000000","credential":"secret-token"}}"#,
    )
    .expect("write credentials");
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("chmod");
}

#[test]
fn loads_a_credential_from_a_private_parent_and_file() {
    let directory = tempfile::tempdir().expect("temp dir");
    let path = private_parent(directory.path()).join("credentials.json");
    write_credentials(&path, 0o600);

    let credentials =
        load_worker_credentials(&path, "https://example.test").expect("private credentials load");
    assert_eq!(credentials.worker_id.as_str(), "0000000000000000");
    assert_eq!(credentials.credential, "secret-token");
}

#[test]
fn binds_credentials_to_the_canonical_hub_origin() {
    let directory = tempfile::tempdir().expect("temp dir");
    let path = private_parent(directory.path()).join("credentials.json");
    write_credentials(&path, 0o600);

    assert!(load_worker_credentials(&path, "HTTPS://Example.Test:443/ignored?q=1").is_ok());
    for other in [
        "https://other.test",
        "http://example.test",
        "example.test",
        "https://user@example.test",
        "wss://example.test",
    ] {
        assert!(
            matches!(
                load_worker_credentials(&path, other),
                Err(CredentialsError::Origin)
            ),
            "{other}"
        );
    }

    fs::write(
        &path,
        r#"{"hubOrigin":"HTTPS://Example.Test:443/","credentials":{"workerId":"0000000000000000","credential":"secret-token"}}"#,
    )
    .expect("write noncanonical origin");
    assert!(matches!(
        load_worker_credentials(&path, "https://example.test"),
        Err(CredentialsError::Origin)
    ));
}

#[test]
fn an_absent_credential_is_reported_as_missing() {
    let directory = tempfile::tempdir().expect("temp dir");
    let parent = private_parent(directory.path());
    let path = parent.join("credentials.json");
    assert!(matches!(
        load_worker_credentials(&path,"https://example.test"),
        Err(CredentialsError::Missing(reported)) if reported == path
    ));

    let absent_parent = directory.path().join("unpaired").join("credentials.json");
    assert!(matches!(
        load_worker_credentials(&absent_parent, "https://example.test"),
        Err(CredentialsError::Missing(_))
    ));
}

#[test]
fn refuses_a_permissive_parent_directory() {
    let directory = tempfile::tempdir().expect("temp dir");
    let parent = directory.path().join("worker");
    fs::create_dir(&parent).expect("create parent");
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).expect("chmod");
    let path = parent.join("credentials.json");
    write_credentials(&path, 0o600);

    assert!(matches!(
        load_worker_credentials(&path, "https://example.test"),
        Err(CredentialsError::Path(PathError::PermissiveMode {
            mode: 0o755,
            ..
        }))
    ));
}

#[test]
fn refuses_a_permissive_credential_file() {
    let directory = tempfile::tempdir().expect("temp dir");
    let path = private_parent(directory.path()).join("credentials.json");
    write_credentials(&path, 0o644);

    assert!(matches!(
        load_worker_credentials(&path, "https://example.test"),
        Err(CredentialsError::Path(PathError::PermissiveMode {
            mode: 0o644,
            ..
        }))
    ));
}

#[test]
fn refuses_a_symlinked_credential_file() {
    let directory = tempfile::tempdir().expect("temp dir");
    let parent = private_parent(directory.path());
    let target = parent.join("target.json");
    write_credentials(&target, 0o600);
    let path = parent.join("credentials.json");
    symlink(&target, &path).expect("symlink credentials");

    assert!(matches!(
        load_worker_credentials(&path,"https://example.test"),
        Err(CredentialsError::Path(PathError::Symlink { path: rejected }))
            if rejected == path
    ));
}
