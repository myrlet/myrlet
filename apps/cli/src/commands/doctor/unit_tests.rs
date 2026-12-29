//! Unit tests for doctor diagnostic helpers.

use super::super::Env;
use super::local::local_checks;
use crate::output::doctor::CheckStatus;

use super::paths::owner_matches;
use super::remote_mcp::{authorization_server, oidc_jwks_uri};
use super::storage::{
    directory_size, disk_is_critically_low, format_bytes, wal_exceeds_threshold,
    LOW_DISK_FREE_BYTES, SQLITE_WAL_WARN_BYTES,
};

#[test]
fn owner_mismatch_is_detected() {
    assert!(owner_matches(1000, 1000));
    assert!(!owner_matches(0, 1000));
}

#[test]
fn wal_and_free_disk_thresholds_use_exact_boundaries() {
    assert!(!wal_exceeds_threshold(SQLITE_WAL_WARN_BYTES));
    assert!(wal_exceeds_threshold(SQLITE_WAL_WARN_BYTES + 1));

    assert!(disk_is_critically_low(
        Some(LOW_DISK_FREE_BYTES - 1),
        Some(LOW_DISK_FREE_BYTES * 20)
    ));
    assert!(!disk_is_critically_low(
        Some(LOW_DISK_FREE_BYTES),
        Some(LOW_DISK_FREE_BYTES * 20)
    ));
    assert!(disk_is_critically_low(
        Some(LOW_DISK_FREE_BYTES * 2),
        Some(LOW_DISK_FREE_BYTES * 100)
    ));
    assert!(!disk_is_critically_low(
        Some(LOW_DISK_FREE_BYTES * 5),
        Some(LOW_DISK_FREE_BYTES * 100)
    ));
    assert!(!disk_is_critically_low(None, Some(10_000)));
}

#[test]
fn byte_sizes_are_compact_and_readable() {
    assert_eq!(format_bytes(0), "0 B");
    assert_eq!(format_bytes(1023), "1023 B");
    assert_eq!(format_bytes(1024), "1.0 KiB");
    assert_eq!(format_bytes(64 * 1024 * 1024), "64 MiB");
    assert_eq!(format_bytes(512 * 1024 * 1024), "512 MiB");
}

#[test]
fn protected_resource_metadata_preserves_the_declared_issuer() {
    assert_eq!(
            authorization_server(
                br#"{"authorization_servers":["https://id.example.test/tenant/","https://backup.example.test"]}"#
            ),
            Ok("https://id.example.test/tenant/".to_string())
        );
    for invalid in [
        b"not json".as_slice(),
        br#"{}"#.as_slice(),
        br#"{"authorization_servers":[]}"#.as_slice(),
        br#"{"authorization_servers":"https://id.example.test"}"#.as_slice(),
        br#"{"authorization_servers":[42]}"#.as_slice(),
        br#"{"authorization_servers":["ftp://id.example.test"]}"#.as_slice(),
        br#"{"authorization_servers":["https://user:pass@id.example.test"]}"#.as_slice(),
        br#"{"authorization_servers":["https://id.example.test?token=secret"]}"#.as_slice(),
    ] {
        assert!(authorization_server(invalid).is_err(), "{invalid:?}");
    }
}

#[test]
fn oidc_discovery_requires_a_matching_issuer_and_valid_jwks_uri() {
    assert_eq!(
            oidc_jwks_uri(
                br#"{"issuer":"https://id.example.test","jwks_uri":"https://id.example.test/keys.json"}"#,
                "https://id.example.test",
            ),
            Ok("https://id.example.test/keys.json".to_string())
        );
    assert_eq!(
            oidc_jwks_uri(
                br#"{"issuer":"https://id.example.test","jwks_uri":"https://id.example.test/keys.json?version=1"}"#,
                "https://id.example.test",
            ),
            Ok("https://id.example.test/keys.json?version=1".to_string())
        );
    assert_eq!(
        oidc_jwks_uri(
            br#"{"jwks_uri":"https://id.example.test/keys.json"}"#,
            "https://id.example.test",
        ),
        Err("issuer is missing")
    );
    assert_eq!(
        oidc_jwks_uri(
            br#"{"issuer":42,"jwks_uri":"https://id.example.test/keys.json"}"#,
            "https://id.example.test",
        ),
        Err("issuer is missing")
    );
    assert_eq!(
            oidc_jwks_uri(
                br#"{"issuer":"https://other.example.test","jwks_uri":"https://id.example.test/keys.json"}"#,
                "https://id.example.test",
            ),
            Err("issuer does not match authorization_servers")
        );
    assert_eq!(
            oidc_jwks_uri(
                br#"{"issuer":"https://id.example.test/","jwks_uri":"https://id.example.test/keys.json"}"#,
                "https://id.example.test",
            ),
            Err("issuer does not match authorization_servers")
        );
    for invalid in [
        b"not json".as_slice(),
        br#"{"issuer":"https://id.example.test"}"#.as_slice(),
        br#"{"issuer":"https://id.example.test","jwks_uri":""}"#.as_slice(),
        br#"{"issuer":"https://id.example.test","jwks_uri":42}"#.as_slice(),
        br#"{"issuer":"https://id.example.test","jwks_uri":"/keys.json"}"#.as_slice(),
        br#"{"issuer":"https://id.example.test","jwks_uri":"ftp://id.example.test/keys.json"}"#
            .as_slice(),
    ] {
        assert!(
            oidc_jwks_uri(invalid, "https://id.example.test").is_err(),
            "{invalid:?}"
        );
    }
}

#[test]
fn vanished_child_contributes_no_bytes() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    std::fs::write(directory.path().join("pruned"), [1, 2, 3])?;
    let entry = std::fs::read_dir(directory.path())?.next().unwrap()?;
    std::fs::remove_file(entry.path())?;
    let mut pending = Vec::new();
    assert_eq!(super::storage::child_size(entry.path(), &mut pending)?, 0);
    assert!(pending.is_empty());
    Ok(())
}

#[test]
fn directory_size_sums_nested_files_without_following_symlinks(
) -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    std::fs::create_dir_all(directory.path().join("nested"))?;
    std::fs::write(directory.path().join("one.bin"), [1, 2, 3])?;
    std::fs::write(directory.path().join("nested/two.bin"), [4, 5])?;
    assert_eq!(directory_size(directory.path())?, Some(5));

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            directory.path().join("one.bin"),
            directory.path().join("link.bin"),
        )?;
        assert!(directory_size(directory.path()).is_err());
    }
    Ok(())
}

fn env_with_home(home: &str) -> Env<'_> {
    Env {
        hub_url: "http://127.0.0.1:4140",
        hub_ca_file: None,
        admin_token: None,
        home: Some(home),
        credential_mode: None,
    }
}

#[test]
fn missing_home_root_reports_a_missing_path_detail() -> std::io::Result<()> {
    let directory = tempfile::tempdir()?;
    let missing = directory.path().join("missing-home");
    let missing_text = missing.display().to_string();
    let (home, _, _) = local_checks(&env_with_home(&missing_text));
    assert_eq!(home.status, CheckStatus::Warn);
    assert!(home.detail.contains("missing"), "{}", home.detail);
    Ok(())
}

#[test]
fn invalid_home_fails_permissions_and_skips_dependent_checks() {
    let (home, worker, data) = local_checks(&env_with_home("relative"));
    assert_eq!(home.status, CheckStatus::Fail);
    assert_eq!(home.detail, "path must be absolute");
    for check in [worker, data] {
        assert_eq!(check.status, CheckStatus::Skipped);
        assert_eq!(
            check.detail,
            format!("MYRLET_HOME is invalid: {}", home.detail)
        );
    }
}
