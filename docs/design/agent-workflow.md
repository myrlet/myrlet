# Agent workflow review scenarios

Use these scenarios to check the observable behavior across process boundaries. The commands and frames below are the implemented contract; the linked architecture documents are authoritative.

## A blocked review Task

A build has been cancelled and its dependent review Task is still `held`. The Owner can inspect the blocking build ID, see its `cancelled` status, and discover which other Tasks depend on it. Replacing that dependency with build C makes the review eligible when C reaches `finished`. If C already finished but no suitable Slot is available, the review appears `queued`. The Owner can inspect the hard requirements and edit them explicitly. See the [Task lifecycle](../architecture/task-model.md#submission-and-readiness).

## Two Harnesses finishing on one machine

The prompt for execution A supplies `done` with A’s Task ID. A calls it and receives a local acknowledgment while its process is still alive. The Hub can have its Result before the Worker observes process-group end and reports Finish. After Slot reuse, replay A’s command and verify that B’s Result and lifecycle remain untouched. Compare the [local command boundary](../architecture/platform.md#execution-local-cli-commands) with the [Worker’s wakeup and claim](../architecture/worker-protocol.md#wakeup-and-claim).

## Acceptance scenarios

Exercise the [reporting contract](../architecture/hub-api.md#worker-progress-result-finish-and-activity-reporting-http) and [read visibility](../architecture/authorization.md#task-read-visibility) as well as ordinary pickup.

| Scenario | Expected observation |
| --- | --- |
| Worker A stays silent. The Hub wakes B, then both claim. | Before either claim the Task is `queued` with no claim. After the race exactly one claim exists. A lost claim acknowledgment recovers the winning assignment. |
| Sync A times out, local content changes to B, and the Worker reconnects. | After the monotonic `observedAtMs` stamp advances and B is confirmed, delayed A cannot overwrite B. If A committed but its acknowledgment was lost, restart also converges to B. Exercise both cases independently for Progress and Result. |
| A Harness rewrites `progress.json` and runs `myrlet progress sync <task-id>` while the Worker socket is down, then the Worker restarts. | The command failed with no local receipt; the durable pending intent and the observation stamp persisted before sending are replayed with the same stamp after reconnect, so the lost acknowledgement recovers without a newer value. A newer valid file is sent with a newer stamp, and an invalid or missing file preserves the last accepted Hub value. |
| A stored Hub Result exists when the Worker restarts. | Incomplete recovery and read errors preserve it. After recovery, test an empty file and a confirmed deletion separately. Each clears the Hub Result, and repeating the sync leaves it absent. |

## Boundaries these scenarios pin down

- The atomic pickup exchange covers competing Workers, concurrent cancellation, and a crash between claim and Harness launch. A coordination-only parent closes with `tasks finish` once its own work is done.
- Local Worker signaling and its acknowledgment boundary: a duplicate `done` for an old Task leaves a newer Task on the same Slot untouched.
- Digest inputs are the exact Markdown bytes; the Hub enforces Task ownership and the monotonic `observedAtMs` stamp at its write boundary.
- Global reads and operator bootstrap: a Harness can read Tasks but cannot cancel one or rotate a credential. Bearer, Task ownership, current-connection, and file-safety checks are preserved.

Pre-release formats can change directly, with no shims. The [Result reader](https://github.com/myrlet/myrlet/issues/9) renders the latest Task detail independently.
