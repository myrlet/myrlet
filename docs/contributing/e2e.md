# E2E Testing

Myrlet tests drive real HTTP/WSS/CLI interfaces over disposable temporary `MYRLET_HOME` directories and ephemeral loopback ports, inspecting SQLite and local Worker state read-only. No production debug or mutation endpoints exist.

## Current coverage

| Layer | Scope |
| --- | --- |
| **Protocol & Store** | DTO round-trips, SQLite schema invariants, idempotency, precondition checks, event backfill |
| **Hub API & WSS** | Auth, pairing, Task submit/Tree/Bundle, wakeup and claim, cancel, SSE resume, HTTP Progress/Result/Finish |
| **Worker & Adapters** | Claim/handoff idempotency via local files, Progress file watch, Process/Harness adapter launch & cancel |
| **Integration E2E** | Real `hub` + `worker` + `myrlet` CLI end-to-end over WSS/HTTP, including reconnect & restart |

## Planned with #41

| Area | Behavior |
| --- | --- |
| **Authorization** | Ownership and takeover. |
| **Worker protocol** | Connection-token write fencing. |
| **Harness integration** | Activity timeline (`prompt`, `message`, `toolCall` upserts) and the run record, per [Harness integration — Activity capture](../architecture/harness-integration.md#activity-capture). |
| **Worker local state** | Per-Task directory and in-memory index. |
| **Restart recovery** | Process identity and Slot release. |
| **Process safety** | Single-instance locks. |
| **Worker trust** | Approval gate and latest-only inventory reporting. |

## Submission, claim, and Result acceptance

The [scenarios](../design/agent-workflow.md#acceptance-scenarios) cover an unclaimed wakeup, two racing claims, a lost claim acknowledgment, delayed writes following reconnect, and recovered empty or deleted Result files, plus global reads and denied administrative writes. The Current coverage layers are the implemented behaviors the suite exercises.

## Evidence Boundaries

- Process Executor E2E proves the tested process path, not every external LLM Harness, and the Process executor captures no Activity; Activity parsing is verified against recorded Harness output, and a real Harness must run in an isolated VM or container.
- Missing Progress or disconnects preserve uncertainty and never prove termination or failure.
