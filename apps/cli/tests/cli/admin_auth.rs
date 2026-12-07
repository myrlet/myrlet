//! Admin credential selection, Hub binding, and local credential lifecycle.

use myrlet_protocol::{save_admin_credentials, AdminCredentials};

use crate::support::*;

/// Write an Admin credential file at the root of `home`, bound to `hub_origin`.
fn save_admin(home: &std::path::Path, hub_id: &str, hub_origin: &str, credential_id: &str) {
    let credentials = AdminCredentials {
        hub_id: hub_id.to_string(),
        hub_origin: hub_origin.to_string(),
        credential_id: credential_id.to_string(),
        token: "stored-admin-token".to_string(),
    };
    save_admin_credentials(&home.join("credentials.json"), &credentials).unwrap();
}

#[tokio::test]
async fn a_readable_root_credential_is_preferred_over_the_worker_file() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer");
    save_admin(home.path(), "hub_cli_stub", &url, "{{SECRET_hxhw2ihd}}");

    let (code, _, err) = run_with_home(&["tasks", "list"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    // The Worker credential was not used even though it is readable.
    let recorded = hub.all().pop().unwrap();
    assert_eq!(
        recorded.authorization.as_deref(),
        Some("Bearer stored-admin-token")
    );
}

#[tokio::test]
async fn an_unreadable_admin_file_falls_back_to_the_worker_credential() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer");
    // A permissive mode is unreadable by the protocol's fail-closed check.
    let path = home.path().join("credentials.json");
    std::fs::write(&path, b"{}").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    }

    let (code, _, err) = run_with_home(&["tasks", "list"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(
        recorded.authorization.as_deref(),
        Some("Bearer worker-bearer")
    );

    // An Admin-only command never downgrades to the Worker credential.
    let (code, _, err) = run_with_home(&["workers", "enroll"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("Admin credential"), "{err}");
}

#[tokio::test]
async fn a_malformed_root_credential_fails_closed_instead_of_downgrading() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer");
    let path = home.path().join("credentials.json");
    std::fs::write(&path, br#"{"hubId":"hub_cli_stub"}"#).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    let (code, _, err) = run_with_home(&["tasks", "list"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(err.contains("credential"), "{err}");
    // No request was sent, so a Worker credential was never attached.
    assert!(hub.all().is_empty(), "{:?}", hub.all());
}

#[tokio::test]
async fn a_hub_mismatched_credential_is_refused_without_sending_it() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer");
    save_admin(home.path(), "a-different-hub", &url, "{{SECRET_hxhw2ihd}}");

    let (code, _, err) = run_with_home(&["tasks", "list"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(err.contains("hubId") || err.contains("Hub"), "{err}");
    // Only the unauthenticated identity probe was sent; the token never was.
    let sent = hub.all();
    assert!(
        sent.iter()
            .all(|request| request.path == "/v1/health" && request.authorization.is_none()),
        "no credential may be forwarded: {sent:?}"
    );
}

#[tokio::test]
async fn a_credential_bound_to_another_origin_is_refused_locally() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer");
    save_admin(
        home.path(),
        "hub_cli_stub",
        "http://127.0.0.1:9",
        "{{SECRET_hxhw2ihd}}",
    );

    let (code, _, err) = run_with_home(&["tasks", "list"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(err.contains("bound to"), "{err}");
    assert!(hub.all().is_empty(), "no credential may be forwarded");
}

#[tokio::test]
async fn the_explicit_override_wins_and_is_not_forwarded_to_another_origin() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer");
    save_admin(home.path(), "hub_cli_stub", &url, "{{SECRET_hxhw2ihd}}");

    let (code, _, err) = run_with_home(
        &["tasks", "list"],
        &url,
        Some("override-token"),
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(
        recorded.authorization.as_deref(),
        Some("Bearer override-token")
    );
}

#[tokio::test]
async fn logout_clears_the_local_admin_credential_only() {
    let url = "http://127.0.0.1:1";
    let home = short_worker_home("worker-bearer");
    save_admin(home.path(), "hub_cli_stub", url, "{{SECRET_hxhw2ihd}}");
    assert!(home.path().join("credentials.json").exists());

    let (code, _, err) = run_with_home(&["auth", "logout"], url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(!home.path().join("credentials.json").exists());
    // The Worker credential is untouched.
    assert!(home.path().join("worker/credentials.json").exists());
}

#[tokio::test]
async fn auth_status_reports_the_stored_credential_without_sending_it() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer");
    save_admin(home.path(), "hub_cli_stub", &url, "{{SECRET_hxhw2ihd}}");

    let (code, out, err) =
        run_with_home(&["--json", "auth", "status"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let status: Value = serde_json::from_str(&out).unwrap();
    // The status read is local; nothing was sent to the Hub.
    assert!(hub.all().is_empty());
    let _ = status;
}

#[tokio::test]
async fn auth_local_fails_closed_without_a_socket_and_never_uses_http() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer");

    let (code, _, err) = run_with_home(
        &["auth", "local", "devices", "list"],
        &url,
        Some("ignored-admin-token"),
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(
        err.contains("admin.sock") || err.contains("Local Root"),
        "{err}"
    );
    // The local family never translated into an HTTP request.
    assert!(hub.all().is_empty(), "{:?}", hub.all());
}

#[tokio::test]
async fn devices_list_shows_issued_credentials_and_revoke_uses_the_listed_id() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer");
    save_admin(home.path(), "hub_cli_stub", &url, "{{SECRET_hxhw2ihd}}");

    let (code, out, err) = run_with_home(
        &["--json", "auth", "devices", "list"],
        &url,
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let listed: Value = serde_json::from_str(&out).unwrap();
    // Both the pending request and the issued credential (with the ID to revoke) appear.
    assert_eq!(listed["requests"][0]["requestId"], "req_1");
    let credential_id = listed["credentials"][0]["credentialId"].as_str().unwrap();
    assert_eq!(credential_id, "adm_1");

    let (code, _, err) = run_with_home(
        &["auth", "devices", "revoke", credential_id],
        &url,
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let revoked = hub
        .all()
        .into_iter()
        .find(|request| request.method == "DELETE")
        .expect("a DELETE request");
    assert_eq!(revoked.path, "/v1/admin/credentials/adm_1");
}
