//! Blocking attention watch. Store polls borrow a command permit; the wait does not.

use std::future::Future;
use std::time::Duration;

use protocol::{EventName, WatchAttentionArgs};
use tokio::sync::broadcast;
use tokio::time::Instant;

use super::super::{api, text};
use super::scan::{deadline_stops_scan, AttentionStep, AttentionWatcher};
use crate::state::HubState;

/// Borrow one command permit for a single store poll, never for the watch sleep.
async fn under_command_permit<T>(
    state: &HubState,
    work: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    let permit = state
        .command_permits
        .clone()
        .try_acquire_owned()
        .map_err(|_| api(crate::error::ApiError::service_unavailable()))?;
    let outcome = work.await;
    drop(permit);
    outcome
}

pub(in crate::mcp::tools) async fn watch_attention<Fut: Future<Output = Result<(), String>>>(
    state: &HubState,
    args: Result<WatchAttentionArgs, String>,
    revalidate: impl Fn() -> Fut,
) -> Result<String, String> {
    let (space, timeout, continuation) = args?.into_parts()?;
    let _watch_permit = state
        .stream_permits
        .clone()
        .try_acquire_owned()
        .map_err(|_| api(crate::error::ApiError::service_unavailable()))?;
    // A watch may block for up to a day. Hold a command permit only around each
    // store poll so a readonly caller cannot starve Owner and Admin writes while
    // it sleeps. Each step reads at most one Inbox page and one Space Chat page
    // inside a fixed page/match/byte budget. Budget exhaustion returns an opaque
    // continuation cursor so the next call resumes the same walk losslessly.
    let deadline = Instant::now() + Duration::from_secs(timeout);
    let mut shutdown = state.shutdown_signal();
    // Subscribe before reading the baseline so a burst right after the baseline is captured.
    let mut events = state.events.subscribe();
    let mut watcher = match continuation {
        Some(continuation) => {
            under_command_permit(state, AttentionWatcher::resume(state, space, &continuation))
                .await?
        }
        None => under_command_permit(state, AttentionWatcher::baseline(state, space)).await?,
    };
    loop {
        if state.is_shutting_down() {
            return Err("the Hub is shutting down".to_owned());
        }
        if deadline_stops_scan(watcher.scan_in_flight(), Instant::now() >= deadline) {
            return text(&watcher.deadline_decision());
        }
        let step = under_command_permit(state, async {
            let step = watcher.step(state).await?;
            revalidate().await?;
            Ok(step)
        })
        .await?;
        match step {
            AttentionStep::Continue => continue,
            AttentionStep::Ready(decision) => return text(decision.as_ref()),
            AttentionStep::Idle => {}
        }
        if deadline_stops_scan(watcher.scan_in_flight(), Instant::now() >= deadline) {
            return text(&watcher.deadline_decision());
        }
        let fallback = (Instant::now() + Duration::from_secs(1)).min(deadline);
        let mut wake_at = fallback;
        loop {
            let sleep = tokio::time::sleep_until(wake_at);
            tokio::pin!(sleep);
            tokio::select! {
                _ = &mut sleep => break,
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        return Err("the Hub is shutting down".to_owned());
                    }
                }
                received = events.recv() => match received {
                    Ok(event) if EventName::parse(&event.event().kind).is_some() => {
                        // Coalesce a rapid notification burst so one authoritative poll
                        // observes the whole burst instead of only its first message. The
                        // regular 1-second fallback check bounds the wait.
                        wake_at = (Instant::now() + Duration::from_millis(50)).min(fallback);
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        wake_at = (Instant::now() + Duration::from_millis(50)).min(fallback);
                    }
                    Err(broadcast::error::RecvError::Closed) => {
                        tokio::select! {
                            _ = tokio::time::sleep_until(wake_at) => {}
                            changed = shutdown.changed() => {
                                if changed.is_err() || *shutdown.borrow() {
                                    return Err("the Hub is shutting down".to_owned());
                                }
                            }
                        }
                        break;
                    }
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use protocol::WatchAttentionArgs;

    use super::watch_attention;
    use crate::state::HubState;

    fn watch_state() -> (HubState, tempfile::TempDir) {
        let home = tempfile::tempdir().unwrap();
        let config = crate::config::HubConfig::load(Some(home.path())).unwrap();
        let state = HubState::new(
            config,
            std::sync::Arc::new(store::HubStore::open_in_memory().unwrap()),
        );
        (state, home)
    }

    #[tokio::test]
    async fn watch_attention_does_not_hold_a_command_permit_while_waiting() {
        let (state, _home) = watch_state();
        let capacity = state.command_permits.available_permits();
        let watch_capacity = state.stream_permits.available_permits();
        let mut watch = Box::pin(watch_attention(
            &state,
            Ok(WatchAttentionArgs {
                space_id: None,
                timeout_seconds: Some(30),
                continuation: None,
            }),
            || async { Ok(()) },
        ));
        let waiting = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let pending = futures::poll!(&mut watch).is_pending();
                if pending
                    && state.command_permits.available_permits() == capacity
                    && state.stream_permits.available_permits() == watch_capacity - 1
                {
                    return;
                }
                assert!(pending, "watch returned before entering its wait");
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert!(
            waiting.is_ok(),
            "watch held a command permit across its wait"
        );
        let _pool = state
            .command_permits
            .try_acquire_many(capacity as u32)
            .expect("a waiting watch must not occupy the command pool");
        drop(watch);
        assert_eq!(state.stream_permits.available_permits(), watch_capacity);
    }

    #[tokio::test]
    async fn watch_attention_fails_fast_when_the_command_pool_is_full() {
        let (state, _home) = watch_state();
        let watch_capacity = state.stream_permits.available_permits();
        let _pool = state
            .command_permits
            .try_acquire_many(state.command_permits.available_permits() as u32)
            .unwrap();
        let error = tokio::time::timeout(
            Duration::from_secs(2),
            watch_attention(
                &state,
                Ok(WatchAttentionArgs {
                    space_id: None,
                    timeout_seconds: Some(30),
                    continuation: None,
                }),
                || async { Ok(()) },
            ),
        )
        .await
        .expect("a full command pool must not make the watch wait")
        .expect_err("baseline cannot poll without a command permit");
        assert!(error.contains("not accepting new commands"), "{error}");
        assert_eq!(state.stream_permits.available_permits(), watch_capacity);
    }

    #[tokio::test]
    async fn watch_attention_rejects_at_stream_capacity_before_subscribing() {
        let (state, _home) = watch_state();
        let capacity = state.stream_permits.available_permits();
        let command_capacity = state.command_permits.available_permits();
        let receivers = state.events.live_receiver_count();
        let _held = state
            .stream_permits
            .try_acquire_many(capacity as u32)
            .unwrap();

        let error = tokio::time::timeout(
            Duration::from_secs(2),
            watch_attention(
                &state,
                Ok(WatchAttentionArgs {
                    space_id: None,
                    timeout_seconds: Some(30),
                    continuation: None,
                }),
                || async { Ok(()) },
            ),
        )
        .await
        .expect("a full stream pool must reject without queueing")
        .expect_err("no watch permit is available");
        assert!(error.contains("not accepting new commands"), "{error}");
        assert_eq!(state.events.live_receiver_count(), receivers);
        assert_eq!(state.command_permits.available_permits(), command_capacity);

        drop(_held);
        let mut watch = Box::pin(watch_attention(
            &state,
            Ok(WatchAttentionArgs {
                space_id: None,
                timeout_seconds: Some(30),
                continuation: None,
            }),
            || async { Ok(()) },
        ));
        let waiting = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let pending = futures::poll!(&mut watch).is_pending();
                if pending && state.stream_permits.available_permits() == capacity - 1 {
                    return;
                }
                assert!(pending, "an admitted watch must enter its wait");
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert!(
            waiting.is_ok(),
            "the released watch permit was not acquired"
        );
        assert_eq!(state.command_permits.available_permits(), command_capacity);
        drop(watch);
        assert_eq!(state.stream_permits.available_permits(), capacity);
    }
}
