//! Targeted idle/round waits, protected claims, and bounded concurrent reads.

use std::time::{Duration, Instant};

use super::*;

#[tokio::test]
async fn until_idle_waits_for_an_actionable_idle_only() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    // A running Task is not idle, so the wait must keep polling until the status changes.
    set_status(&hub, id, "running");
    let url = start(hub.clone()).await;
    let args = ["--json", "watch", id, "--until", "idle", "--timeout", "4"];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        wait_while(|| task_reads(&hub, id) == 0).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_status(&hub, id, "idle");
    });
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "idle");
    assert_eq!(
        decision["terminal"],
        json!([{ "id": id, "status": "idle" }])
    );
}

#[tokio::test]
async fn an_open_round_never_satisfies_a_round_wait() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    // Round 2 is open, so the wait must time out rather than report success.
    hub.open_rounds
        .lock()
        .unwrap()
        .entry(id.to_string())
        .or_default()
        .insert(2);
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &["--json", "watch", id, "--round", "2", "--timeout", "1"],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    assert_eq!(parse_decision(&out)["outcome"], "timeout");
}

#[tokio::test]
async fn pending_round_watch_issues_one_authoritative_read_per_poll() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    // The fixture has Round 2 open (settled = 1, observed = 2), so every poll is
    // unresolved and must use only the Task record that already carries the Round state.
    let url = start(hub.clone()).await;
    let (code, out, err) = run(
        &["--json", "watch", id, "--round", "2", "--timeout", "2"],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    assert_eq!(parse_decision(&out)["outcome"], "timeout");
    assert_eq!(round_reads(&hub, id), 0, "no separate Round read is issued");
    assert!(
        (1..=2).contains(&task_reads(&hub, id)),
        "one authoritative Task read per polling round"
    );
}

#[tokio::test]
async fn a_round_that_can_no_longer_settle_is_unavailable() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    // The Task is terminal and its claim is released, so no later report can settle Round 9.
    set_status(&hub, id, "cancelled");
    hub.released_claims.lock().unwrap().insert(id.into());
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &["--json", "watch", id, "--round", "9", "--timeout", "5"],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "unavailable", "{out}");
    assert_eq!(decision["remaining"], json!([id]));
}

#[tokio::test]
async fn a_cancelled_task_with_a_protected_claim_keeps_waiting_for_its_round() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    // Cancellation is terminal immediately, but this claim still protects the Slot until the
    // Worker proves termination. Work accepted before cancellation may still settle a Round,
    // so the wait stays honest instead of declaring the Round impossible.
    set_status(&hub, id, "cancelled");
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &["--json", "watch", id, "--round", "9", "--timeout", "1"],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    assert_eq!(parse_decision(&out)["outcome"], "timeout");
}

#[tokio::test]
async fn a_failed_task_with_a_protected_claim_cannot_settle_or_start_another_round() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    // A failed Task retains its claim until Finish, but its latest Round already settled
    // and it can never start or settle another Round.
    set_status(&hub, id, "failed");
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &["--json", "watch", id, "--round", "9", "--timeout", "5"],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "unavailable", "{out}");
    assert_eq!(decision["remaining"], json!([id]));

    let (code, out, err) = run(
        &[
            "--json",
            "watch",
            id,
            "--until",
            "settled",
            "--timeout",
            "5",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "unavailable", "{out}");
    assert_eq!(decision["remaining"], json!([id]));
}

#[tokio::test]
async fn round_watch_distinguishes_settled_and_not_yet_observed() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    let url = start(hub.clone()).await;

    // An already settled Round returns from one authoritative Task read whose Round aggregates
    // derive from durable Rounds, so a previous idle can never be mistaken for the requested
    // Round and no separate Round detail read is needed.
    let (out, err) = ok(&["--json", "watch", id, "--round", "1"], &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{ "id": id, "round": 1 }]));
    assert_eq!(
        task_reads(&hub, id),
        1,
        "a settled Round poll is one authoritative Task read"
    );
    assert_eq!(round_reads(&hub, id), 0);
    assert_eq!(hub.all().pop().unwrap().path, format!("/v1/tasks/{id}"));

    // A Round the Hub has not observed keeps waiting instead of failing.
    set_status(&hub, id, "idle");
    let (code, out, err) = run(
        &["--json", "watch", id, "--round", "9", "--timeout", "1"],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert!(task_reads(&hub, id) >= 2);
    assert_eq!(round_reads(&hub, id), 0);
}

#[tokio::test]
async fn targeted_watch_bounds_concurrent_task_reads() {
    let hub = Hub::default();
    let targets: Vec<String> = (0..24).map(|index| format!("WATCH{index:011}")).collect();
    for id in &targets[..targets.len() - 1] {
        set_status(&hub, id, "running");
    }
    let terminal = targets.last().unwrap();
    set_status(&hub, terminal, "finished");
    for id in &targets {
        delay_task_read(&hub, id, Duration::from_millis(80));
    }
    let url = start(hub.clone()).await;
    let mut args: Vec<&str> = vec!["--json", "watch"];
    args.extend(targets.iter().map(String::as_str));

    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "terminal");
    assert_eq!(decision["terminal"][0]["id"], terminal.as_str());
    assert_eq!(
        decision["remaining"],
        json!(targets[..targets.len() - 1]
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()),
        "argument order is preserved"
    );
    let peak = *hub.task_reads_max_in_flight.lock().unwrap();
    assert!(peak > 1, "healthy targets still poll concurrently: {peak}");
    assert!(peak <= 8, "aggregate request fan-out is bounded: {peak}");
}

#[tokio::test]
async fn a_slow_concurrency_window_does_not_starve_a_later_terminal_target() {
    let hub = Hub::default();
    let targets: Vec<String> = (0..9).map(|index| format!("WATCH{index:011}")).collect();
    for id in &targets[..8] {
        set_status(&hub, id, "running");
        delay_task_read(&hub, id, Duration::from_secs(5));
    }
    let terminal = targets.last().unwrap();
    set_status(&hub, terminal, "finished");
    let url = start(hub.clone()).await;
    let mut args: Vec<&str> = vec!["--json", "watch", "--timeout", "4"];
    args.extend(targets.iter().map(String::as_str));

    let started = Instant::now();
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "the later target is read once a bounded read finishes"
    );
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "terminal");
    assert_eq!(decision["terminal"][0]["id"], terminal.as_str());
    assert_eq!(decision["remaining"].as_array().unwrap().len(), 8);
}

#[tokio::test]
async fn targeted_watch_rejects_more_targets_than_the_bound_before_contacting_the_hub() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let targets: Vec<String> = (0..65).map(|index| format!("WATCH{index:011}")).collect();
    let mut args: Vec<&str> = vec!["watch"];
    args.extend(targets.iter().map(String::as_str));

    let (code, out, err) = ok_err(&args, &url).await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(out.is_empty(), "{out}");
    assert!(err.contains("64"), "{err}");
    assert!(
        hub.all().is_empty(),
        "a usage error never starts a Hub request"
    );
}
