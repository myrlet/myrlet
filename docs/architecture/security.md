# Security and Trust Boundaries

Myrlet secures its own control plane (HTTP, SSE, WSS, and Myrlet-owned files). It does **not** sandbox Harnesses or manage Harness Provider Credentials.

Authentication principals, permission tiers, Task ownership, read visibility, pairing, and Worker trust gates are owned by [Authorization and Worker trust](authorization.md). This document owns transport, filesystem, and untrusted-input safety.

## Transport and Filesystem Safety

- **Mandatory TLS verification**: `wss://` connections always verify the Hub TLS certificate chain and hostname against Mozilla roots, plus any extra trust anchors in the operator-supplied `hubCaFile` bundle. No option disables verification. Plaintext `ws://` / `http://` is for loopback or private container networks only.
- **Current connection and monotonic stamps**: The Hub tracks one in-memory current WSS connection per Worker and drops frames from a superseded connection. Worker Progress and Result writes carry monotonic `observedAtMs` stamps, and the Hub rejects a value that moves backwards, so a delayed write can never undo a newer committed value; Activity rows are keyed by an ordered `seq`. The connection token required on every Worker HTTP write, and its stale-write rejection, are owned by [Worker protocol — Current connection](worker-protocol.md#current-connection).
- **Single-instance locks**: `MYRLET_HOME/hub/hub.lock` and `MYRLET_HOME/worker/worker.lock` are exclusive, non-blocking OS locks held for the process lifetime and released by the kernel on any exit, so a second process on the same `MYRLET_HOME` fails closed instead of sharing or corrupting state. See [Storage — Single-instance locks](storage.md#single-instance-locks).
- **Path safety**: Hub and Worker reject `MYRLET_HOME` inside a Git repository, `..` traversal, symlinked databases/credentials/locks/state directories, `worker.yaml`, and per-Task directories, and group/world-accessible (`>0700` dir / `>0600` file) managed paths. Myrlet fails closed instead of silently `chmod`-ing operator files. The canonical layout lives in [Storage](storage.md).

## Non-Invasive Harness Boundary (Explicitly No Sandbox)

- Myrlet provides **no** filesystem, network, process, device, resource, Session, or Workspace isolation for Harnesses. A Harness runs with the OS permissions of the Worker process/container chosen by the operator.
- **Mandatory VM or container isolation**: Myrlet launches Harnesses in a single unrestricted mode (`--dangerously-skip-permissions` / `--dangerously-bypass-approvals-and-sandbox`; see [Harness integration — Launch and isolation](harness-integration.md#launch-and-isolation)). A Harness can therefore reach everything the Worker user can, so **a Worker MUST run in an isolated VM or container**. The isolation is external to Myrlet, never provided by it.
- Harness Provider Credentials (LLM API keys, CLI logins) are 100% Harness/operator-owned. Myrlet never stores, injects, rotates, or inspects them.
- **Accepted risk**: When a Harness invokes the `myrlet` CLI on the same OS account, it operates under whatever credentials are exposed to that account. Operators who require isolation must apply OS users, containers, VMs, or network policies externally. Ownership is a coordination boundary between Workers, not isolation between Agents on one Worker.
- **Progress, Summary, Activity, and the run record are untrusted text**: Myrlet bounds payload sizes and validates JSON shape, but does not guarantee secret redaction. Captured tool inputs and outputs may contain secrets; they are stored on the Hub with the same read scope as the Task (claimed Worker, Owner, Admin) and are not redacted.
- **Result is untrusted Markdown**: Hub stores and bounds it as opaque text. The Web UI renders it with raw HTML disabled and no remote image loading, and only `http(s)`/`mailto` links are clickable. The Worker reads `result.md` through a no-symlink, owner-only (`0600` file, `0700` directory) open and never modifies it.
- **Secrets handling**: The Hub extracts and stores only credential hashes, and the Admin token stays in trusted operator hands. Never place tokens, pairing codes, or Provider Credentials in Task prompts, data, logs, or command arguments.
