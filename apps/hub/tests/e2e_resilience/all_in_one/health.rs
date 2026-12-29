//! Health/version reporting through the all-in-one Hub process.

use std::time::Duration;

use super::entrypoint::{wait_worker_approved, Fixture};
use crate::harness::{binaries, free_port};

#[tokio::test]
async fn the_running_all_in_one_hub_reports_status_version_and_revision() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let bind = format!("127.0.0.1:{}", free_port());

    let mut entry = fixture.start(&hub_bin, &worker_bin, &cli_bin, &home, &bind, "health.log");
    wait_worker_approved(&entry, &cli_bin, &home, "the local worker approved");

    let response = reqwest::Client::new()
        .get(format!("{}/v1/health", entry.hub_url))
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .expect("GET /v1/health");
    assert_eq!(response.status(), 200);
    let body: serde_json::Value = response.json().await.expect("health JSON");
    assert_eq!(body["status"], "ok", "{body}");
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"), "{body}");
    if let Some(revision) = body.get("revision") {
        let revision = revision.as_str().expect("revision is a string");
        assert!(
            matches!(revision.len(), 40 | 64)
                && revision.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "revision is a full Git object id: {body}"
        );
    }
    assert!(
        body.get("hubId").is_none(),
        "health is liveness only: {body}"
    );

    entry.stop();
}
