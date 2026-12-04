# End-to-end testing

Start with the suite that crosses the boundary you changed. The [local build steps](ci.md#check-the-application-locally) prepare the Web assets and executables used by the tests.

| What you need to verify | Where to look |
| --- | --- |
| The CLI submits a Task, the Hub dispatches it, and the Worker reports Progress and Result | [Cross-process scenarios](../../apps/hub/tests/e2e_resilience/), including [the process fixture](../../apps/hub/tests/e2e_resilience/e2e_process.rs) |
| Hub HTTP/WSS authorization, connection fencing, Activity, or SSE replay | [Hub API tests](../../apps/hub/tests/api/) |
| A Worker reconnects, recovers after a restart, or retries an unacknowledged report | [Worker runtime tests](../../apps/worker/tests/runtime/) |
| An adapter interprets Harness output or a local Task record survives recovery | [Worker core](../../crates/worker/src/activity/) and [Worker integration tests](../../crates/worker/tests/) |
| A state transition or ownership check commits atomically | [Store tests](../../crates/store/tests/) |

The cross-process suite uses disposable data roots and loopback ports. To run it after building the workspace binaries:

```bash
cargo test -p myrlet-hub --test e2e_resilience
```

The Process fixture exercises dispatch and reporting without an LLM. To verify an installed Claude Code, Codex, or Pi executor, run a real invocation in the isolated Worker environment using the [Harness setup guide](../guides/harness-setup.md). For expected behavior under claim races, lost acknowledgements, and reconnects, see the [workflow acceptance scenarios](../design/agent-workflow.md#acceptance-scenarios).
