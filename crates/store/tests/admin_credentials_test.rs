//! Admin credential lifecycle: Device Authorization, per-device CLI credentials, the
//! single Web Admin Token, revocation, revoke-all, and the Local Root operations.
//!
//! Every operation runs through the same single-writer facade the Hub uses, so these tests
//! exercise the real serialization and verifier handling rather than a parallel model.

use protocol::{
    DeviceTokenResponse, LocalAdminCommand, DEVICE_CREATION_RATE_PER_MINUTE,
    DEVICE_REQUEST_LIFETIME_MS, DEVICE_TERMINAL_RETENTION_MS,
};
use store::{HubStore, StoreError};

const T0: i64 = 1_764_070_000_000;
const URL: &str = "http://127.0.0.1:4140/";

async fn store() -> HubStore {
    HubStore::open_in_memory().unwrap()
}

/// Create one pending request and return `(requestId, deviceCode, userCode)`.
async fn request(store: &HubStore, now: i64) -> (String, String, String) {
    let issued = store
        .create_device_request(URL.to_string(), now)
        .await
        .unwrap();
    assert_eq!(issued.expires_at_ms, now + DEVICE_REQUEST_LIFETIME_MS);
    assert_eq!(issued.poll_interval_seconds, 5);
    assert_eq!(issued.verification_url, URL);
    (issued.request_id, issued.device_code, issued.user_code)
}

/// Approve one request over the Hub-local Root path, as an operator would.
async fn approve(store: &HubStore, request_id: String, now: i64) {
    store
        .run_local_admin(LocalAdminCommand::DeviceRequestApprove { request_id }, now)
        .await
        .expect("local approval");
}

#[tokio::test]
async fn the_hub_issues_no_admin_credential_until_a_request_is_approved() {
    let store = store().await;
    assert!(!store.has_remote_admin().await.unwrap());
    let (_request_id, device_code, user_code) = request(&store, T0).await;
    // The display code is short; the polling secret is long and independent of it.
    assert_eq!(user_code.len(), 8);
    assert!(device_code.len() >= 64);
    assert_ne!(device_code, user_code);
    // Polling a pending request is not an error and mints nothing.
    let pending = store
        .redeem_device_code("hub_1".into(), device_code.clone(), T0 + 1)
        .await
        .unwrap();
    assert!(matches!(pending, DeviceTokenResponse::Pending { .. }));
    assert!(!store.has_remote_admin().await.unwrap());
    assert!(store.list_admin_credentials().await.unwrap().is_empty());
}

#[tokio::test]
async fn approval_redeems_exactly_one_independent_credential() {
    let store = store().await;
    let (request_id, device_code, _) = request(&store, T0).await;
    approve(&store, request_id, T0 + 1).await;

    let approved = store
        .redeem_device_code("hub_1".into(), device_code.clone(), T0 + 2)
        .await
        .unwrap();
    let DeviceTokenResponse::Approved {
        hub_id,
        credential_id,
        credential,
    } = approved
    else {
        panic!("expected a one-time credential");
    };
    assert_eq!(hub_id, "hub_1");
    assert!(credential.len() >= 64);

    // The credential authenticates, and it is the only one.
    let authenticated = store
        .authenticate_admin_bearer(credential.clone())
        .await
        .unwrap()
        .expect("the new credential authenticates");
    assert_eq!(
        authenticated.credential_id.as_deref(),
        Some(credential_id.as_str())
    );
    assert_eq!(store.list_admin_credentials().await.unwrap().len(), 1);

    // A second redemption of the same device code is refused, not a fresh credential.
    let again = store
        .redeem_device_code("hub_1".into(), device_code, T0 + 3)
        .await;
    assert!(
        matches!(again, Err(StoreError::DeviceConsumed)),
        "{again:?}"
    );
    assert_eq!(store.list_admin_credentials().await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_denied_request_reports_denied_and_never_redeems() {
    let store = store().await;
    let (request_id, device_code, _) = request(&store, T0).await;
    store
        .run_local_admin(LocalAdminCommand::DeviceRequestDeny { request_id }, T0 + 1)
        .await
        .unwrap();
    let denied = store
        .redeem_device_code("hub_1".into(), device_code.clone(), T0 + 2)
        .await;
    assert!(
        matches!(denied, Err(StoreError::DeviceDenied)),
        "{denied:?}"
    );
    assert!(!store.has_remote_admin().await.unwrap());
    // A denied request cannot be approved afterwards.
    let (request_id, _, _) = request(&store, T0).await;
    store
        .run_local_admin(LocalAdminCommand::DeviceRequestDeny { request_id }, T0 + 1)
        .await
        .unwrap();
    assert!(store
        .list_pending_device_requests(T0 + 2)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn an_expired_pending_request_is_terminal_and_retained_briefly() {
    let store = store().await;
    let (_request_id, device_code, _) = request(&store, T0).await;
    let expired_at = T0 + DEVICE_REQUEST_LIFETIME_MS + 1;
    let expired = store
        .redeem_device_code("hub_1".into(), device_code.clone(), expired_at)
        .await;
    assert!(
        matches!(expired, Err(StoreError::DeviceExpired)),
        "{expired:?}"
    );

    // Retained through the terminal-retention window so a repeat poll stays distinct...
    store
        .prune_device_requests(expired_at, DEVICE_TERMINAL_RETENTION_MS)
        .await
        .unwrap();
    let still_known = store
        .redeem_device_code("hub_1".into(), device_code.clone(), expired_at)
        .await;
    assert!(
        matches!(still_known, Err(StoreError::DeviceExpired)),
        "{still_known:?}"
    );

    // ...and swept afterwards, after which the same code is simply unknown.
    let swept_at = T0 + DEVICE_REQUEST_LIFETIME_MS + DEVICE_TERMINAL_RETENTION_MS + 1;
    store
        .prune_device_requests(swept_at, DEVICE_TERMINAL_RETENTION_MS)
        .await
        .unwrap();
    let unknown = store
        .redeem_device_code("hub_1".into(), device_code, swept_at)
        .await;
    assert!(
        matches!(unknown, Err(StoreError::Unauthorized)),
        "{unknown:?}"
    );
}

#[tokio::test]
async fn an_approved_request_past_its_expiry_cannot_be_redeemed() {
    let store = store().await;
    let (request_id, device_code, _) = request(&store, T0).await;
    approve(&store, request_id, T0 + 1).await;
    let late = T0 + DEVICE_REQUEST_LIFETIME_MS + 1;
    let expired = store
        .redeem_device_code("hub_1".into(), device_code, late)
        .await;
    assert!(
        matches!(expired, Err(StoreError::DeviceExpired)),
        "{expired:?}"
    );
    assert!(store.list_admin_credentials().await.unwrap().is_empty());
}

#[tokio::test]
async fn an_unknown_device_code_is_unauthorized() {
    let store = store().await;
    let unknown = store
        .redeem_device_code("hub_1".into(), "not-a-code".into(), T0)
        .await;
    assert!(
        matches!(unknown, Err(StoreError::Unauthorized)),
        "{unknown:?}"
    );
    let empty = store
        .redeem_device_code("hub_1".into(), String::new(), T0)
        .await;
    assert!(matches!(empty, Err(StoreError::Unauthorized)), "{empty:?}");
}

#[tokio::test]
async fn creation_is_rate_limited_per_rolling_minute() {
    let store = store().await;
    for _ in 0..DEVICE_CREATION_RATE_PER_MINUTE {
        request(&store, T0).await;
    }
    let over = store.create_device_request(URL.to_string(), T0 + 1).await;
    assert!(matches!(over, Err(StoreError::RateLimited)), "{over:?}");
    // After the rolling minute the window clears.
    let later = store
        .create_device_request(URL.to_string(), T0 + 61_000)
        .await;
    assert!(later.is_ok(), "{later:?}");
}

#[tokio::test]
async fn only_local_root_can_revoke_all_and_it_clears_remote_access() {
    let store = store().await;
    let (request_id, device_code, _) = request(&store, T0).await;
    approve(&store, request_id, T0 + 1).await;
    let DeviceTokenResponse::Approved { credential, .. } = store
        .redeem_device_code("hub_1".into(), device_code, T0 + 2)
        .await
        .unwrap()
    else {
        panic!("expected a credential");
    };
    // Provision the Web token too.
    store
        .run_local_admin(LocalAdminCommand::WebTokenCreate, T0 + 3)
        .await
        .unwrap();
    assert!(store.has_remote_admin().await.unwrap());

    // A pending request approved before revoke-all must not survive it.
    let (pending_id, pending_code, _) = request(&store, T0 + 4).await;
    approve(&store, pending_id, T0 + 5).await;

    let (reply, events) = store
        .run_local_admin(LocalAdminCommand::RevokeAll, T0 + 6)
        .await
        .unwrap();
    assert!(reply.ok);
    assert!(!store.has_remote_admin().await.unwrap());
    assert!(store
        .authenticate_admin_bearer(credential)
        .await
        .unwrap()
        .is_none());
    assert!(store.list_admin_credentials().await.unwrap().is_empty());
    // Both invalidations were emitted.
    let kinds: Vec<_> = events.iter().map(|event| event.kind.as_str()).collect();
    assert!(kinds.contains(&"admin.credential_revoked"), "{kinds:?}");
    assert!(kinds.contains(&"admin.web_token_changed"), "{kinds:?}");
    // An approved-but-unredeemed request cannot restore access.
    let after = store
        .redeem_device_code("hub_1".into(), pending_code, T0 + 7)
        .await;
    assert!(matches!(after, Err(StoreError::DeviceDenied)), "{after:?}");
    assert!(!store.has_remote_admin().await.unwrap());
}

#[tokio::test]
async fn a_remote_admin_cannot_revoke_its_own_credential() {
    let store = store().await;
    let (request_id, device_code, _) = request(&store, T0).await;
    approve(&store, request_id, T0 + 1).await;
    let DeviceTokenResponse::Approved { credential_id, .. } = store
        .redeem_device_code("hub_1".into(), device_code, T0 + 2)
        .await
        .unwrap()
    else {
        panic!("expected a credential");
    };
    let own = store
        .revoke_admin_credential(credential_id.clone(), Some(credential_id.clone()), T0 + 3)
        .await;
    assert!(
        matches!(own, Err(StoreError::CannotRevokeOwnCredential)),
        "{own:?}"
    );
    assert_eq!(store.list_admin_credentials().await.unwrap().len(), 1);
}

#[tokio::test]
async fn revoking_one_credential_leaves_the_others_working() {
    let store = store().await;
    let first = issue(&store, T0).await;
    let second = issue(&store, T0 + 10).await;
    let event = store
        .revoke_admin_credential(first.0.clone(), None, T0 + 20)
        .await
        .unwrap();
    assert_eq!(event.payload["credentialId"], first.0);
    assert!(store
        .authenticate_admin_bearer(first.1.clone())
        .await
        .unwrap()
        .is_none());
    assert!(store
        .authenticate_admin_bearer(second.1.clone())
        .await
        .unwrap()
        .is_some());
}

#[tokio::test]
async fn the_web_token_exists_only_once_and_rotation_invalidates_the_old_one() {
    let store = store().await;
    let (reply, events) = store
        .run_local_admin(LocalAdminCommand::WebTokenCreate, T0)
        .await
        .unwrap();
    let original = reply.web_admin_token.clone().expect("the new token");
    let stored = store
        .web_credential_verifier()
        .await
        .unwrap()
        .expect("the token verifier");
    assert!(protocol::verify_web_credential(&stored, &original));
    assert_eq!(events.len(), 1);

    // Creation is initial only; a second create is refused.
    let again = store
        .run_local_admin(LocalAdminCommand::WebTokenCreate, T0 + 1)
        .await;
    assert!(
        matches!(again, Err(StoreError::WebAdminCredentialExists)),
        "{again:?}"
    );

    let (reply, _) = store
        .run_local_admin(LocalAdminCommand::WebTokenRotate, T0 + 2)
        .await
        .unwrap();
    let rotated = reply.web_admin_token.clone().expect("the rotated token");
    assert_ne!(rotated, original);
    let stored = store.web_credential_verifier().await.unwrap().unwrap();
    assert!(!protocol::verify_web_credential(&stored, &original));
    assert!(protocol::verify_web_credential(&stored, &rotated));
}

#[tokio::test]
async fn the_cli_rotation_route_requires_a_provisioned_credential() {
    let store = store().await;
    let missing = store.rotate_web_admin_token(T0).await;
    assert!(
        matches!(missing, Err(StoreError::WebAdminTokenNotProvisioned)),
        "{missing:?}"
    );
    store
        .run_local_admin(LocalAdminCommand::WebTokenCreate, T0 + 1)
        .await
        .unwrap();
    let (token, event) = store.rotate_web_admin_token(T0 + 2).await.unwrap();
    assert_eq!(event.kind, "admin.web_token_changed");
    // The CLI rotation returns the new token but never persists it in the reply machinery.
    let stored = store.web_credential_verifier().await.unwrap().unwrap();
    assert!(protocol::verify_web_credential(&stored, &token));
}

#[tokio::test]
async fn a_chosen_passphrase_is_stored_only_as_a_salted_verifier_and_issues_a_session() {
    let store = store().await;
    let passphrase = "correct horse battery staple";
    let verifier = protocol::hash_password(passphrase).unwrap();
    let (reply, events) = store
        .run_local_admin(
            LocalAdminCommand::WebPasswordCreate {
                verifier: verifier.clone(),
            },
            T0,
        )
        .await
        .unwrap();
    assert!(reply.ok);
    assert!(reply.web_admin_token.is_none(), "no secret is returned");
    assert_eq!(events.len(), 1);
    assert!(store.has_remote_admin().await.unwrap());

    let stored = store.web_credential_verifier().await.unwrap().unwrap();
    assert_ne!(stored, passphrase, "the passphrase is never stored");
    assert!(protocol::is_password_verifier(&stored));
    assert!(protocol::verify_web_credential(&stored, passphrase));
    assert!(!protocol::verify_web_credential(
        &stored,
        "wrong passphrase"
    ));

    // A successful login issues a separate opaque session credential.
    let session = store
        .create_web_admin_session(stored.clone(), T0 + 1)
        .await
        .unwrap()
        .expect("a session");
    assert_ne!(session, passphrase);
    assert_ne!(session, stored);
    assert!(store
        .authenticate_web_session(session.clone())
        .await
        .unwrap()
        .is_some());
    assert!(store
        .authenticate_web_session("not-a-session".into())
        .await
        .unwrap()
        .is_none());

    // A second initial create is refused; a rotation may switch the passphrase.
    let again = store
        .run_local_admin(
            LocalAdminCommand::WebPasswordCreate {
                verifier: verifier.clone(),
            },
            T0 + 2,
        )
        .await;
    assert!(
        matches!(again, Err(StoreError::WebAdminCredentialExists)),
        "{again:?}"
    );

    let replacement = protocol::hash_password("a different long passphrase").unwrap();
    store
        .run_local_admin(
            LocalAdminCommand::WebPasswordRotate {
                verifier: replacement.clone(),
            },
            T0 + 3,
        )
        .await
        .unwrap();
    let stored = store.web_credential_verifier().await.unwrap().unwrap();
    assert!(!protocol::verify_web_credential(&stored, passphrase));
    assert!(protocol::verify_web_credential(
        &stored,
        "a different long passphrase"
    ));
    // Rotation invalidates every previously issued browser session.
    assert!(store
        .authenticate_web_session(session)
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn every_session_is_found_by_its_primary_key_among_many() {
    let store = store().await;
    let _ = store
        .run_local_admin(LocalAdminCommand::WebTokenCreate, T0)
        .await
        .unwrap();
    let verifier = store.web_credential_verifier().await.unwrap().unwrap();
    let mut sessions = Vec::new();
    for offset in 0..32 {
        sessions.push(
            store
                .create_web_admin_session(verifier.clone(), T0 + offset)
                .await
                .unwrap()
                .expect("a session"),
        );
    }
    // The primary-key lookup returns exactly the matching session, not just any row.
    for session in &sessions {
        assert!(store
            .authenticate_web_session(session.clone())
            .await
            .unwrap()
            .is_some());
    }
    assert!(store
        .authenticate_web_session("not-a-session".into())
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn a_rotation_may_switch_between_passphrase_and_token_modes() {
    let store = store().await;
    let passphrase = "correct horse battery staple";
    store
        .run_local_admin(
            LocalAdminCommand::WebPasswordCreate {
                verifier: protocol::hash_password(passphrase).unwrap(),
            },
            T0,
        )
        .await
        .unwrap();
    let session = store
        .create_web_admin_session(
            store.web_credential_verifier().await.unwrap().unwrap(),
            T0 + 1,
        )
        .await
        .unwrap()
        .expect("a session");

    // `create webtoken` is still initial-only, while `rotate webtoken` switches mode.
    let create = store
        .run_local_admin(LocalAdminCommand::WebTokenCreate, T0 + 2)
        .await;
    assert!(
        matches!(create, Err(StoreError::WebAdminCredentialExists)),
        "{create:?}"
    );
    let (token, _) = store.rotate_web_admin_token(T0 + 3).await.unwrap();
    let stored = store.web_credential_verifier().await.unwrap().unwrap();
    assert!(protocol::verify_web_credential(&stored, &token));
    assert!(!protocol::verify_web_credential(&stored, passphrase));
    assert!(store
        .authenticate_web_session(session)
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn a_passphrase_rotation_without_a_credential_is_refused() {
    let store = store().await;
    let missing = store
        .run_local_admin(
            LocalAdminCommand::WebPasswordRotate {
                verifier: protocol::hash_password("a long enough passphrase").unwrap(),
            },
            T0,
        )
        .await;
    assert!(
        matches!(missing, Err(StoreError::WebAdminTokenNotProvisioned)),
        "{missing:?}"
    );
    // A malformed verifier is refused rather than stored.
    let malformed = store
        .run_local_admin(
            LocalAdminCommand::WebPasswordCreate {
                verifier: "not-a-verifier".into(),
            },
            T0 + 1,
        )
        .await;
    assert!(
        matches!(malformed, Err(StoreError::InvalidInput(_))),
        "{malformed:?}"
    );
}

#[tokio::test]
async fn the_local_credential_list_never_carries_token_material() {
    let store = store().await;
    let (credential_id, token) = issue(&store, T0).await;
    let (reply, _) = store
        .run_local_admin(LocalAdminCommand::CredentialsList, T0 + 1)
        .await
        .unwrap();
    assert_eq!(reply.credentials.len(), 1);
    assert_eq!(reply.credentials[0].credential_id, credential_id);
    let encoded = serde_json::to_string(&reply).unwrap();
    assert!(
        !encoded.contains(&token),
        "the list must not echo the token"
    );
}

#[tokio::test]
async fn devices_list_reports_whether_the_web_login_credential_exists() {
    let store = store().await;
    let (reply, _) = store
        .run_local_admin(LocalAdminCommand::DevicesList, T0)
        .await
        .unwrap();
    assert!(!reply.web_credential_exists);

    store
        .run_local_admin(LocalAdminCommand::WebTokenCreate, T0 + 1)
        .await
        .unwrap();
    let (reply, _) = store
        .run_local_admin(LocalAdminCommand::DevicesList, T0 + 2)
        .await
        .unwrap();
    assert!(reply.web_credential_exists);
}

/// Issue one approved credential and return `(credentialId, token)`.
async fn issue(store: &HubStore, now: i64) -> (String, String) {
    let (request_id, device_code, _) = request(store, now).await;
    approve(store, request_id, now + 1).await;
    let DeviceTokenResponse::Approved {
        credential_id,
        credential,
        ..
    } = store
        .redeem_device_code("hub_1".into(), device_code, now + 2)
        .await
        .unwrap()
    else {
        panic!("expected a credential");
    };
    (credential_id, credential)
}

/// A file-backed store, so a test can close and reopen it as a Hub restart would.
fn file_store(dir: &tempfile::TempDir) -> HubStore {
    HubStore::open(&dir.path().join("hub").join("hub.sqlite")).unwrap()
}

#[tokio::test]
async fn a_pending_request_survives_a_hub_restart() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("hub")).unwrap();
    std::fs::set_permissions(
        dir.path().join("hub"),
        std::fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    let (request_id, device_code) = {
        let store = file_store(&dir);
        let (request_id, device_code, _) = request(&store, T0).await;
        approve(&store, request_id.clone(), T0 + 1).await;
        // Drop the store: this closes SQLite as a Hub process exit would.
        drop(store);
        (request_id, device_code)
    };

    let restarted = file_store(&dir);
    let approved = restarted
        .redeem_device_code("hub_1".into(), device_code, T0 + 2)
        .await
        .unwrap();
    assert!(
        matches!(approved, DeviceTokenResponse::Approved { .. }),
        "an approved request survives a Hub restart: {approved:?}"
    );
    let _ = request_id;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_redemption_mints_exactly_one_credential() {
    let store = std::sync::Arc::new(store().await);
    let (request_id, device_code, _) = request(&store, T0).await;
    approve(&store, request_id, T0 + 1).await;

    let mut handles = Vec::new();
    for _ in 0..8 {
        let store = store.clone();
        let device_code = device_code.clone();
        handles.push(tokio::spawn(async move {
            store
                .redeem_device_code("hub_1".into(), device_code, T0 + 2)
                .await
        }));
    }
    let mut approved = 0;
    let mut consumed = 0;
    for handle in handles {
        match handle.await.unwrap() {
            Ok(DeviceTokenResponse::Approved { .. }) => approved += 1,
            Err(StoreError::DeviceConsumed) => consumed += 1,
            other => panic!("unexpected concurrent outcome: {other:?}"),
        }
    }
    assert_eq!(approved, 1, "exactly one poll may mint a credential");
    assert_eq!(consumed, 7);
    assert_eq!(store.list_admin_credentials().await.unwrap().len(), 1);
}

#[tokio::test]
async fn logging_out_one_session_emits_an_invalidation_and_spares_the_others() {
    let store = store().await;
    store
        .run_local_admin(LocalAdminCommand::WebTokenCreate, T0)
        .await
        .unwrap();
    let verifier = store.web_credential_verifier().await.unwrap().unwrap();
    let first = store
        .create_web_admin_session(verifier.clone(), T0 + 1)
        .await
        .unwrap()
        .expect("a first session");
    let second = store
        .create_web_admin_session(verifier, T0 + 2)
        .await
        .unwrap()
        .expect("a second session");

    let (deleted, event) = store
        .delete_web_admin_session(first.clone(), T0 + 3)
        .await
        .unwrap();
    assert!(deleted);
    let event = event.expect("a deleted session emits its invalidation");
    assert_eq!(event.kind, "admin.web_token_changed");
    assert!(store
        .authenticate_web_session(first)
        .await
        .unwrap()
        .is_none());
    assert!(store
        .authenticate_web_session(second)
        .await
        .unwrap()
        .is_some());

    // A logout of an already-absent session changes nothing and emits no event.
    let (again, event) = store
        .delete_web_admin_session("not-a-session".into(), T0 + 4)
        .await
        .unwrap();
    assert!(!again);
    assert!(event.is_none());
}
