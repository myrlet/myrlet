//! Admin credential lifecycle: per-device CLI credentials issued through authenticated Admin
//! or Local Root, the single Web Admin Token, revocation, revoke-all, and Local Root.
//!
//! Every operation runs through the same single-writer facade the Hub uses, so these tests
//! exercise the real serialization and verifier handling rather than a parallel model.

use protocol::{ApiCredentialTier, LocalAdminCommand};
use store::{HubStore, StoreError};

const T0: i64 = 1_764_070_000_000;

async fn store() -> HubStore {
    HubStore::open_in_memory().unwrap()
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
    let issued = store.issue_admin_credential(T0).await.unwrap().0;
    let (reply, _) = store
        .run_local_admin(LocalAdminCommand::CredentialsList, T0 + 1)
        .await
        .unwrap();
    assert_eq!(reply.credentials.len(), 1);
    assert_eq!(reply.credentials[0].credential_id, issued.credential_id);
    let encoded = serde_json::to_string(&reply).unwrap();
    assert!(
        !encoded.contains(&issued.credential),
        "the list must not echo the token"
    );
}

#[tokio::test]
async fn credential_list_reports_whether_the_web_login_credential_exists() {
    let store = store().await;
    let (reply, _) = store
        .run_local_admin(LocalAdminCommand::CredentialsList, T0)
        .await
        .unwrap();
    assert!(!reply.web_credential_exists);

    store
        .run_local_admin(LocalAdminCommand::WebTokenCreate, T0 + 1)
        .await
        .unwrap();
    let (reply, _) = store
        .run_local_admin(LocalAdminCommand::CredentialsList, T0 + 2)
        .await
        .unwrap();
    assert!(reply.web_credential_exists);
}

#[tokio::test]
async fn local_root_issues_one_time_credentials_distinct_from_web_rotation() {
    let store = store().await;
    let (reply, events) = store
        .run_local_admin(
            LocalAdminCommand::CredentialIssue {
                tier: protocol::ApiCredentialTier::Admin,
                label: None,
            },
            T0,
        )
        .await
        .unwrap();
    assert!(reply.ok);
    let issued = reply.admin_credential.clone().expect("issued credential");
    assert!(issued.credential.len() >= 64);
    assert_eq!(
        events
            .iter()
            .map(|event| event.kind.as_str())
            .collect::<Vec<_>>(),
        vec!["admin.credential_issued"]
    );
    let authenticated = store
        .authenticate_admin_bearer(issued.credential.clone())
        .await
        .unwrap()
        .expect("issued credential authenticates");
    assert_eq!(
        authenticated.credential_id.as_deref(),
        Some(issued.credential_id.as_str())
    );
    // The issued secret is never listed and the reply Debug redacts it.
    let (listed, _) = store
        .run_local_admin(LocalAdminCommand::CredentialsList, T0 + 1)
        .await
        .unwrap();
    assert_eq!(listed.credentials.len(), 1);
    assert!(!serde_json::to_string(&listed)
        .unwrap()
        .contains(&issued.credential));
    assert!(!format!("{reply:?}").contains(&issued.credential));
    // Issuing a CLI credential is distinct from rotating the shared Web credential:
    // no Web credential exists, so rotation is refused and no credential is touched.
    assert!(matches!(
        store.rotate_web_admin_token(T0 + 2).await,
        Err(StoreError::WebAdminTokenNotProvisioned)
    ));
    assert!(store.has_remote_admin().await.unwrap());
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

#[tokio::test]
async fn scoped_credentials_use_self_identifying_tokens_and_list_tier_and_label() {
    let store = store().await;
    let (issued, _) = store
        .issue_admin_credential_with(ApiCredentialTier::Owner, Some("ci bot".to_string()), T0)
        .await
        .unwrap();
    assert_eq!(issued.tier, ApiCredentialTier::Owner);
    assert_eq!(issued.label.as_deref(), Some("ci bot"));
    assert!(issued.credential_id.starts_with("adm_"));
    let prefix = format!("{}.", issued.credential_id);
    assert!(
        issued.credential.starts_with(&prefix),
        "{}",
        issued.credential
    );
    let (_, secret) = protocol::split_self_identifying_credential(&issued.credential).unwrap();

    let full = store
        .authenticate_admin_bearer(issued.credential.clone())
        .await
        .unwrap()
        .expect("full self-identifying credential authenticates");
    assert_eq!(
        full.credential_id.as_deref(),
        Some(issued.credential_id.as_str())
    );
    assert_eq!(full.tier, ApiCredentialTier::Owner);
    let bare = store
        .authenticate_admin_bearer(secret.to_string())
        .await
        .unwrap()
        .expect("bare secret with credential ID also authenticates");
    assert_eq!(bare.credential_id, full.credential_id);
    assert_eq!(bare.tier, ApiCredentialTier::Owner);
    assert!(store
        .authenticate_admin_bearer(format!("{}.wrong", issued.credential_id))
        .await
        .unwrap()
        .is_none());

    let listed = store.list_admin_credentials().await.unwrap();
    let entry = listed
        .iter()
        .find(|entry| entry.credential_id == issued.credential_id)
        .expect("issued credential is listed");
    assert_eq!(entry.tier, ApiCredentialTier::Owner);
    assert_eq!(entry.label.as_deref(), Some("ci bot"));
    let encoded = serde_json::to_string(&listed).unwrap();
    assert!(!encoded.contains(&issued.credential));
    assert!(!encoded.contains(secret));

    assert!(store
        .issue_admin_credential_with(ApiCredentialTier::Readonly, Some("x".repeat(65)), T0 + 1,)
        .await
        .is_err());
}

#[tokio::test]
async fn local_root_issues_scoped_credentials_with_tier_and_label() {
    let store = store().await;
    let (reply, _) = store
        .run_local_admin(
            LocalAdminCommand::CredentialIssue {
                tier: ApiCredentialTier::Readonly,
                label: Some("monitor".to_string()),
            },
            T0,
        )
        .await
        .unwrap();
    let issued = reply.admin_credential.expect("issued credential");
    assert_eq!(issued.tier, ApiCredentialTier::Readonly);
    assert_eq!(issued.label.as_deref(), Some("monitor"));
    let authenticated = store
        .authenticate_admin_bearer(issued.credential)
        .await
        .unwrap()
        .expect("issued readonly credential authenticates");
    assert_eq!(authenticated.tier, ApiCredentialTier::Readonly);
}
