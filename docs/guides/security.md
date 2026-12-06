# Security Operations

This guide covers the operational controls an operator applies around a Myrlet deployment. The authorization model, credential rules, transport enforcement, and explicit no-sandbox boundary are owned by [Authorization, Worker trust, and security](../architecture/authorization.md). This guide tells you what to do; it does not restate the normative rules.

## Isolate every Worker

Myrlet launches Harnesses in one unrestricted mode. A Harness can reach everything the Worker user can, so:

- Run each Worker in a dedicated VM or container. Myrlet provides no sandbox itself.
- Give the Worker only the repositories, mounts, network routes, and OS credentials its Tasks need.
- Do not run untrusted Tasks in a Worker that shares a host account with other sensitive work.

The boundary is owned by [Non-Invasive Harness Boundary](../architecture/authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox).

## Keep Hub and Workers on separate data roots

A Worker that uses the same `MYRLET_HOME` as a Hub is a shared-host deployment. The Hub and its Worker typically run under one OS identity, so every Harness the Worker launches can read Hub-managed files — including the Hub database and, in the all-in-one image, the exported Admin token. Prefer a Worker on its own VM or Host with its own `MYRLET_HOME` for anything untrusted.

The Worker fails closed at startup when it finds Hub state (`hub/hub.sqlite`, `hub/hub.yaml`, `hub/hub.lock`, or `hub/artifacts/`) under its own data root and the operator has not accepted the risk. Accept it explicitly:

```bash
export MYRLET_WORKER_EXECUTION_BOUNDARY=shared
```

Set it in the Worker service environment (for example a systemd unit, or the service `environment:` in Compose). Only the exact value `shared` is accepted; an empty value is treated as unset and any other value is a configuration error. The variable is read by the Worker only.

What the guard does and does not do:

- It detects the supported shared-data-root layout on the Worker's own filesystem. It does not detect a Hub on the same physical machine that uses a different data root, container, namespace, or network, and it does not prove that a Hub is running.
- `shared` records that the operator accepts this deployment. It creates no sandbox, changes no file ownership, and gives the Worker no additional isolation; the Harness can still reach whatever the Worker user can.
- Setting `shared` on a standalone Worker with no Hub footprint changes nothing: it starts silently, and the co-location warning appears only when a footprint really exists.
- `worker pair`, `worker check-config`, and the `myrlet` CLI are unaffected, so setup and diagnostics keep working before the daemon starts.

The all-in-one image (`ghcr.io/myrlet/myrlet`) always shares one data root, so its entrypoint refuses to start unless the service environment sets exactly `MYRLET_WORKER_EXECUTION_BOUNDARY=shared`. See [Deployment — Containers](deployment.md#containers).

## Start the Worker only against a reachable Hub

A Worker becomes ready only after it has authenticated with its Hub: startup must complete one `worker.hello` / `hub.welcome` exchange with a matching Hub and Worker identity, and the execution boundary is re-checked first. Until then it binds no control socket and runs no Task.

- An unavailable Hub, a TLS or DNS failure, a rejected credential, or a mismatched identity stops the Worker with a non-zero exit. Startup is not retried; fix the Hub or the Worker configuration and start it again.
- This ordering also closes a race: a Worker that started before its local Hub could not observe the boundary change, so the re-check happens immediately before the first session is used.
- After the first session, an ordinary disconnect keeps the Worker running. It reconnects with backoff and preserves in-flight work and recovery; do not restart it for a transient Hub outage.

The rule is owned by [Worker protocol — Startup, reconnection, and readiness](../architecture/worker-protocol.md#startup-reconnection-and-readiness); the boundary rule by [Authorization — Non-Invasive Harness Boundary](../architecture/authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox).

## Separate the Admin token

`MYRLET_ADMIN_TOKEN` authenticates the Admin principal. It can administer Workers, credentials, capabilities, Workspaces, and catalogs, so:

- Keep it in a separate trusted operator environment.
- Never expose it to a Worker or Harness environment unless Admin authority is intentionally granted there.
- Do not put it in Task prompts, commands, repository files, images, or logs.

A Worker or Owner Agent uses its Worker's credential at `$MYRLET_HOME/worker/credentials.json` and inherits the Hub-assigned tier. There is no separate Agent credential.

## Use verified TLS beyond loopback

`wss://` always verifies the Hub certificate chain and hostname; there is no disable switch. For a private CA, point `hubCaFile` in `worker.yaml` at the CA bundle. Use plaintext `ws://` / `http://` only on loopback or a private container network; a non-loopback plaintext connection transmits credentials without encryption. Put a TLS reverse proxy in front of a Hub exposed beyond loopback.

## Protect the data root and files

- Set `MYRLET_HOME` to an absolute path on a local filesystem outside any Git checkout.
- Give the service account ownership and keep directories private (`0700`); Myrlet-created files are `0600` where required.
- Do not symlink the database, credentials, locks, state directories, `worker.yaml`, or Task directories.
- Myrlet fails closed on unsafe paths or modes instead of changing operator files. Fix the path or mode yourself; do not work around the check.
- Harness-written `progress.json` and `result.md` should be created with mode `0600`; the startup prompt tells the Harness how to replace them atomically.

The path and lock rules are owned by [Transport and Filesystem Safety](../architecture/authorization.md#transport-and-filesystem-safety) and [Single-instance locks](../architecture/storage.md#single-instance-locks).

## Treat captured content as sensitive

Progress, Summary, Activity, tool inputs and outputs, and the run record are untrusted text and are not redacted. They follow the Task's read scope (claimed Worker, Owner, Admin). Result Markdown is rendered by the Web UI with raw HTML disabled and no remote image loading.

- Do not put credentials or secrets in Task prompts, prompts/skills published to the Hub, or Harness output you expect to be captured.
- Keep Harness Provider Credentials outside `MYRLET_HOME`; Myrlet never stores or injects them.
- Restrict Admin and Owner access accordingly; Owner and Admin can read all Task data and may see captured secrets.

## Rotate and revoke credentials

Use the complete rotation lifecycle in [Hub and Worker management — Rotate and revoke credentials](hub-worker-management.md#rotate-and-revoke-credentials). Rotation invalidates the previous credential and preserves the tier; revocation disconnects the Worker. Import the replacement only while the Worker is stopped, and never place a credential in command arguments, shell history, logs, or shared files. The rules are owned by [Pairing and Worker credentials](../architecture/authorization.md#pairing-and-worker-credentials).

## Secure the Web UI

The Web UI requires an Admin credential and is served same-origin by the Hub with a restrictive CSP. The token is kept in memory and in one origin-bound `sessionStorage` entry with a two-hour expiry; it is cleared on disconnect or `401`. Do not copy the token into URLs, `localStorage`, screenshots, or shared browser profiles.

## Review the trust gate and capabilities

- Keep `requireWorkerApproval` enabled unless you deliberately trust automatic enrollment. Approve only Workers you recognize.
- Publish capability names for environment constraints, not for software a Harness can install itself.
- Review Worker `roles` and `preferredRole` as soft scheduling hints only; they are not authorization.

See [Hub and Worker management](hub-worker-management.md) for the operational commands and [Worker trust and approval](../architecture/authorization.md#worker-trust-and-approval) for the policy semantics.

## Report a vulnerability

Do not use public Issues for security-sensitive reports. Follow [SECURITY.md](../../SECURITY.md) and use GitHub private vulnerability reporting.
