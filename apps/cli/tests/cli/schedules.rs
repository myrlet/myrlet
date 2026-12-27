//! Standalone Schedule authorization, idempotency, and update/delete behavior.

use crate::support::*;

const SCHEDULE_ID: &str = "ABCDEFGHJKMNPQRS";
const WORKER_MODE: (&str, &str) = ("MYRLET_CREDENTIAL_MODE", "worker");

#[tokio::test]
async fn update_schedule_accepts_and_sends_an_idempotency_key() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let target = format!("schedule:{SCHEDULE_ID}");

    let (out, _) = ok(
        &[
            "--json",
            "update",
            &target,
            "--name",
            "Renamed",
            "--idempotency-key",
            "sched-key",
        ],
        &url,
    )
    .await;
    let schedule: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(schedule["name"], "Renamed");

    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "PATCH");
    assert_eq!(recorded.path, format!("/v1/schedules/{SCHEDULE_ID}"));
    assert_eq!(recorded.key.as_deref(), Some("sched-key"));
    assert_eq!(recorded.body["name"], "Renamed");
}

#[tokio::test]
async fn schedule_update_rejects_a_stray_file_before_renaming() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let target = format!("schedule:{SCHEDULE_ID}");
    let (code, _, err) = ok_err(
        &[
            "update",
            &target,
            "--name",
            "Nightly",
            "--file",
            "ignored.json",
            "--idempotency-key",
            "sched-key",
        ],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.contains("--file"), "{err}");
    assert!(hub.all().is_empty());
}

#[tokio::test]
async fn owner_worker_can_delete_schedule_without_an_admin_credential() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let target = format!("schedule:{SCHEDULE_ID}");

    let (code, out, err) = run_with_home_env(
        &[
            "--json",
            "delete",
            &target,
            "--idempotency-key",
            "delete-schedule-1",
        ],
        &url,
        home.path(),
        &[WORKER_MODE],
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let response: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(response["id"], SCHEDULE_ID);
    assert_eq!(response["removed"], true);

    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "DELETE");
    assert_eq!(recorded.path, format!("/v1/schedules/{SCHEDULE_ID}"));
    assert_eq!(recorded.key.as_deref(), Some("delete-schedule-1"));
    assert_eq!(
        recorded.authorization.as_deref(),
        Some("Bearer worker-bearer")
    );
}

#[tokio::test]
async fn uncertain_schedule_delete_reports_the_exact_generated_key() {
    let hub = Hub::default();
    hub.scripted_server_errors
        .lock()
        .unwrap()
        .insert(format!("DELETE /v1/schedules/{SCHEDULE_ID}"), 1);
    let url = start(hub.clone()).await;
    let target = format!("schedule:{SCHEDULE_ID}");

    let (code, _, err) = ok_err(&["delete", &target], &url).await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    let key = hub
        .all()
        .pop()
        .expect("the delete request was sent")
        .key
        .expect("delete schedule always sends an idempotency key");
    assert!(
        err.contains(&format!("retry with --idempotency-key {key}")),
        "an ambiguous delete must report the exact key it used: {err}"
    );
}
