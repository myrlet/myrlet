//! `GET /metrics`: read-only Prometheus exposition for Owner/Admin.
//!
//! The exposition is computed from existing Hub rows plus the in-memory live-connection
//! count. It carries no high-cardinality labels (no Task, Worker, Space, Session, or model
//! identifiers) and no credential or filesystem material.

use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::auth::require_global_reader;
use crate::error::ApiError;
use crate::state::HubState;

/// Prometheus text exposition format.
const PROMETHEUS_CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

/// `GET /metrics`: read-only gauges and counters with bounded labels only.
pub async fn metrics(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_global_reader(&state, &headers).await?;
    crate::http::read_page(&state, async {
        let online = state.online_map().len();
        let counts = state.store.prometheus_counts().await?;
        let body = render(online, &counts);
        Ok((
            StatusCode::OK,
            [(header::CONTENT_TYPE, PROMETHEUS_CONTENT_TYPE)],
            body,
        )
            .into_response())
    })
    .await
}

fn render(online: usize, counts: &store::stats::PrometheusCounts) -> String {
    let mut out = String::new();
    out.push_str("# HELP myrlet_workers_online Number of Workers with a live Hub connection.\n");
    out.push_str("# TYPE myrlet_workers_online gauge\n");
    out.push_str(&format!("myrlet_workers_online {online}\n"));

    out.push_str("# HELP myrlet_tasks Number of execution Tasks by current status.\n");
    out.push_str("# TYPE myrlet_tasks gauge\n");
    let statuses = [
        ("draft", counts.tasks.draft),
        ("held", counts.tasks.held),
        ("queued", counts.tasks.queued),
        ("starting", counts.tasks.starting),
        ("running", counts.tasks.running),
        ("idle", counts.tasks.idle),
        ("closing", counts.tasks.closing),
        ("finished", counts.tasks.finished),
        ("failed", counts.tasks.failed),
        ("cancelled", counts.tasks.cancelled),
    ];
    for (status, count) in statuses {
        out.push_str(&format!("myrlet_tasks{{status=\"{status}\"}} {count}\n"));
    }

    out.push_str("# HELP myrlet_tasks_finished_total Cumulative number of finished Tasks.\n");
    out.push_str("# TYPE myrlet_tasks_finished_total counter\n");
    out.push_str(&format!(
        "myrlet_tasks_finished_total {}\n",
        counts.tasks.finished
    ));
    out.push_str("# HELP myrlet_tasks_failed_total Cumulative number of failed Tasks.\n");
    out.push_str("# TYPE myrlet_tasks_failed_total counter\n");
    out.push_str(&format!(
        "myrlet_tasks_failed_total {}\n",
        counts.tasks.failed
    ));

    out.push_str("# HELP myrlet_rounds_total Cumulative number of Rounds.\n");
    out.push_str("# TYPE myrlet_rounds_total counter\n");
    out.push_str(&format!("myrlet_rounds_total {}\n", counts.rounds));

    let tokens = [
        (
            "myrlet_tokens_input_total",
            "Cumulative reported non-cached input tokens.",
            counts.tokens.input_tokens,
        ),
        (
            "myrlet_tokens_output_total",
            "Cumulative reported output tokens.",
            counts.tokens.output_tokens,
        ),
        (
            "myrlet_tokens_cache_read_total",
            "Cumulative reported cache read tokens.",
            counts.tokens.cache_read_tokens,
        ),
        (
            "myrlet_tokens_cache_write_total",
            "Cumulative reported cache write tokens.",
            counts.tokens.cache_write_tokens,
        ),
    ];
    for (name, help, value) in tokens {
        out.push_str(&format!("# HELP {name} {help}\n"));
        out.push_str(&format!("# TYPE {name} counter\n"));
        out.push_str(&format!("{name} {}\n", value.unwrap_or(0)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::render;
    use protocol::Usage;
    use store::stats::PrometheusCounts;

    #[test]
    fn renders_stable_metric_names_and_no_high_cardinality_labels() {
        let counts = PrometheusCounts {
            tasks: protocol::TaskStatusCounts {
                finished: 2,
                failed: 1,
                ..protocol::TaskStatusCounts::default()
            },
            rounds: 7,
            tokens: Usage {
                input_tokens: Some(100),
                output_tokens: Some(50),
                cache_read_tokens: None,
                cache_write_tokens: Some(0),
                reasoning_tokens: Some(9),
            },
        };
        let text = render(3, &counts);
        assert!(text.contains("myrlet_workers_online 3\n"));
        assert!(text.contains("myrlet_tasks{status=\"failed\"} 1\n"));
        assert!(text.contains("myrlet_tasks_finished_total 2\n"));
        assert!(text.contains("myrlet_rounds_total 7\n"));
        assert!(text.contains("myrlet_tokens_input_total 100\n"));
        assert!(text.contains("myrlet_tokens_cache_read_total 0\n"));
        assert!(text.contains("myrlet_tokens_cache_write_total 0\n"));
        for line in text.lines().filter(|line| !line.starts_with('#')) {
            let labels = line
                .split_once('{')
                .and_then(|(_, rest)| rest.split_once('}'))
                .map(|(labels, _)| labels)
                .unwrap_or("");
            assert!(
                labels.is_empty() || labels.starts_with("status=\""),
                "unexpected label set: {line}"
            );
        }
    }
}
