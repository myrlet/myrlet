# E2E Testing

Myrlet tests drive real HTTP/WSS/CLI interfaces over disposable temporary `MYRLET_HOME` directories and ephemeral loopback ports, inspecting SQLite and local Worker state read-only. No production debug or mutation endpoints exist.

## Test layers

| Layer | Location | What it proves |
| --- | --- | --- |
| **Unit** | `crates/*/src` (`#[cfg(test)]`) | DTO round-trips, path/permission rules, SQLite invariants, parsers |
| **In-process integration** | `apps/hub/tests/*_test.rs`, `crates/*/tests` | Hub routes, authorization, trust gates, SSE, store transactions, Worker runtime against a stub Hub |
| **Cross-process E2E** | `apps/hub/tests/e2e_resilience/`, `apps/hub/tests/e2e_process_test.rs` | Real `hub` + `worker` + `myrlet` binaries over loopback, including restarts and crashes |

The cross-process suites are the only ones that exercise the real assembly (environment, credentials, connection handshake, process supervision). In-process suites are where race, authorization, and protocol detail are pinned down cheaply.

## Cross-process coverage

| Suite | Scope |
| --- | --- |
| `e2e_process_test` | enroll → pair → check-config → online → Progress/Result → claim → cancel; Harness `myrlet done` and Result clear after Finish |
| `dispatch` | A queued Task waits for a compatible Worker; Worker restart resync (no double submit, offline cancel replay); capability-based Slot selection |
| `long_task` | Silent long Task finishes with its own Result; configured >2h timeout is not shortened; Hub outage across process exit replays Result and Finish once (opt-in real-duration case is `#[ignore]`) |
| `all_in_one` | The production `docker/myrlet-start.sh` entrypoint: fresh install, recovery from paired-but-unapproved state, secondary Worker stays pending, unexpected daemon exits, restart identity reuse, process-group cleanup on panic/timeout |
| `locks` | A second `hub`, a second `worker` daemon, and `worker pair` under a running daemon each fail closed naming the holder PID; `SIGKILL` releases the lock for a fresh Hub |
| `result_boundary` | An unreadable local Result file never clears or replaces the Hub copy |
| `tiers` | A `worker`-tier credential is denied global reads, an `owner`-tier credential is allowed, and the Admin token is rejected as a Worker claim |
| `idempotency` | The same `Idempotency-Key` replay returns the original Task across a Hub restart |

## In-process coverage (summary)

| Area | Where |
| --- | --- |
| Protocol & Store | `crates/protocol/tests`, `crates/store/tests` (schema, idempotency, preconditions, readiness, event backfill) |
| Hub API & WSS | `apps/hub/tests/hub_test.rs` (claim/finish/cancel/result/progress, dispatch idempotency, stale epoch) |
| Authorization & trust | `authorization_test.rs`, `trust_api_test.rs`, `principal_separation_test.rs` |
| SSE | `sse_authorization_test.rs`, `sse_shutdown_test.rs` |
| Worker runtime | `apps/worker/tests/*` (adapter lifecycle, config reload, recovery, shutdown drain, WSS TLS) |

## Acceptance scenarios

The [scenarios](../design/agent-workflow.md#acceptance-scenarios) cover an unclaimed wakeup, racing claims, a lost claim acknowledgment, delayed writes following reconnect, and recovered empty or deleted Result files, plus global reads and denied administrative writes. Racing claims, delayed writes, and empty/absent Result files are pinned at the store and Worker layers; the cross-process suites exercise entity pickup, restart replay, and unreadable-file preservation.

## Evidence Boundaries

- Process Executor E2E proves the tested process path, not every external LLM Harness.
- Missing Progress or disconnects preserve uncertainty and never prove termination or failure.
- Activity capture (Tool Calls and Summary) is specified in the architecture contract but not yet implemented or covered.

## Running

```bash
# Every cross-process suite (the long real-duration case stays ignored)
cargo build --workspace --bins
cargo test -p myrlet-hub --test e2e_resilience --test e2e_process_test

# The opt-in real two-hour-class run
MYRLET_LONG_TASK_SECONDS=7500 cargo test -p myrlet-hub \
    --test e2e_resilience a_real_duration_long_task -- --ignored --nocapture
```

`all_in_one` needs Bash 4.3+ (`wait -n`); set `MYRLET_TEST_BASH` if `bash` on `PATH` is older.
