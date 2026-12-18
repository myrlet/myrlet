#![allow(unused_imports)]

//! Read-only Prometheus `/metrics`: text format, bounded labels, no secrets, and global
//! reader authorization.

use std::collections::HashMap;

use crate::common::*;

async fn seed_metrics_fixture(hub: &Hub) {
    let sql = "\
        INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, status, \
            created_at_ms, updated_at_ms) VALUES \
            ('0000000000000011','0000000000000011',1,'general','secret-title-marker','{}','finished',1,1), \
            ('0000000000000012','0000000000000012',1,'general','t','{}','failed',1,1), \
            ('0000000000000013','0000000000000013',1,'general','t','{}','cancelled',1,1), \
            ('0000000000000014','0000000000000014',1,'general','t','{}','queued',1,1), \
            ('0000000000000015','0000000000000015',1,'general','t','{}','running',1,1); \
        INSERT INTO task_rounds (task_id, number, started_at_ms, ended_at_ms, has_usage, \
            usage_input_tokens, usage_output_tokens, usage_cache_read_tokens, \
            usage_cache_write_tokens) VALUES \
            ('0000000000000011',1,10,20,1,100,20,300,5), \
            ('0000000000000012',1,30,50,1,50,0,0,0);";
    hub.store().execute_test_sql(sql.to_string()).await.unwrap();
}

/// Validate the subset of Prometheus text exposition format the Hub emits and return the
/// label sets by metric name.
fn check_exposition(body: &str) -> HashMap<String, Vec<String>> {
    assert!(
        body.ends_with('\n'),
        "every exposition line ends with a newline"
    );
    let mut helps = std::collections::HashSet::new();
    let mut types = HashMap::new();
    let mut labels_by_metric: HashMap<String, Vec<String>> = HashMap::new();
    for line in body.lines() {
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("# HELP ") {
            let name = rest.split_whitespace().next().unwrap();
            assert!(helps.insert(name.to_string()), "duplicate HELP for {name}");
            continue;
        }
        if let Some(rest) = line.strip_prefix("# TYPE ") {
            let mut parts = rest.split_whitespace();
            let name = parts.next().unwrap();
            let kind = parts.next().unwrap();
            assert!(
                matches!(kind, "gauge" | "counter"),
                "unexpected metric type: {line}"
            );
            assert!(types.insert(name.to_string(), kind.to_string()).is_none());
            continue;
        }
        assert!(!line.starts_with('#'), "unexpected comment line: {line}");
        let (sample, value) = line.rsplit_once(' ').expect("sample and value");
        let parsed: f64 = value.parse().expect("valid Prometheus sample value");
        assert!(parsed >= 0.0, "negative sample value: {line}");
        let (name, label) = match sample.split_once('{') {
            Some((name, rest)) => {
                let labels = rest.strip_suffix('}').expect("closed label set");
                (name, Some(labels.to_string()))
            }
            None => (sample, None),
        };
        assert!(
            !name.is_empty()
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_'),
            "invalid metric name: {name}"
        );
        if let Some(labels) = &label {
            let value = labels
                .strip_prefix("status=\"")
                .and_then(|rest| rest.strip_suffix('"'))
                .unwrap_or_else(|| panic!("high-cardinality or unexpected label: {line}"));
            assert!(
                matches!(
                    value,
                    "draft"
                        | "held"
                        | "queued"
                        | "starting"
                        | "running"
                        | "idle"
                        | "closing"
                        | "finished"
                        | "failed"
                        | "cancelled"
                ),
                "unbounded status label value: {value}"
            );
        }
        labels_by_metric
            .entry(name.to_string())
            .or_default()
            .push(label.unwrap_or_default());
    }
    for name in labels_by_metric.keys() {
        assert!(helps.contains(name), "missing HELP for {name}");
        assert!(types.contains_key(name), "missing TYPE for {name}");
    }
    labels_by_metric
}

#[tokio::test]
async fn metrics_exposes_only_bounded_labels_and_global_reader_auth() {
    let hub = start().await;
    let (worker_id, credential, _socket, _connection) = hub.enrolled().await;
    seed_metrics_fixture(&hub).await;

    let response = reqwest::Client::new()
        .get(format!("{}/metrics", hub.base))
        .bearer_auth(ADMIN)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    let content_type = response.headers()["content-type"].to_str().unwrap();
    assert!(
        content_type.starts_with("text/plain") && content_type.contains("version=0.0.4"),
        "{content_type}"
    );
    let body = response.text().await.unwrap();

    let labels = check_exposition(&body);
    assert_eq!(labels["myrlet_workers_online"], [""]);
    assert_eq!(
        labels["myrlet_tasks"].len(),
        10,
        "one bounded series per status"
    );
    assert_eq!(labels["myrlet_tasks_finished_total"], [""]);
    assert_eq!(labels["myrlet_tasks_failed_total"], [""]);
    assert_eq!(labels["myrlet_rounds_total"], [""]);
    for name in [
        "myrlet_tokens_input_total",
        "myrlet_tokens_output_total",
        "myrlet_tokens_cache_read_total",
        "myrlet_tokens_cache_write_total",
    ] {
        assert_eq!(labels[name], [""], "{name}");
    }

    for expected in [
        "myrlet_workers_online 1\n",
        "myrlet_tasks{status=\"finished\"} 1\n",
        "myrlet_tasks{status=\"failed\"} 1\n",
        "myrlet_tasks{status=\"cancelled\"} 1\n",
        "myrlet_tasks{status=\"queued\"} 1\n",
        "myrlet_tasks{status=\"running\"} 1\n",
        "myrlet_tasks{status=\"draft\"} 0\n",
        "myrlet_tasks_finished_total 1\n",
        "myrlet_tasks_failed_total 1\n",
        "myrlet_rounds_total 2\n",
        "myrlet_tokens_input_total 150\n",
        "myrlet_tokens_output_total 20\n",
        "myrlet_tokens_cache_read_total 300\n",
        "myrlet_tokens_cache_write_total 5\n",
    ] {
        assert!(body.contains(expected), "missing {expected:?} in:\n{body}");
    }

    // No secrets, identifiers, titles, or paths reach the exposition.
    for forbidden in [
        ADMIN,
        credential.as_str(),
        worker_id.as_str(),
        "0000000000000011",
        "secret-title-marker",
        "workerId",
        "taskId",
        "spaceId",
        "Authorization",
    ] {
        assert!(
            !body.contains(forbidden),
            "leaked {forbidden:?} in:\n{body}"
        );
    }

    let unauth = hub.request("GET", "/metrics", None, None, None).await;
    assert_eq!(unauth.0, 401, "{}", unauth.1);
    let worker = hub
        .request("GET", "/metrics", Some(&credential), None, None)
        .await;
    assert_eq!(worker.0, 403, "{}", worker.1);
    assert_eq!(worker.1["requiredTier"], "owner");

    hub.set_tier(&worker_id, "owner").await;
    let owner = hub
        .request("GET", "/metrics", Some(&credential), None, None)
        .await;
    assert_eq!(owner.0, 200, "{}", owner.1);

    let post = hub
        .request("POST", "/metrics", Some(ADMIN), None, None)
        .await;
    assert_eq!(post.0, 405, "{}", post.1);
}
