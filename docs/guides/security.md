# Security Operations

By the end of this guide you will have applied the operational controls around a deployment: isolated Workers, separate data roots, protected Admin credentials, verified TLS, safe file permissions, and reviewed trust gates. The authorization model, credential rules, transport enforcement, and explicit no-sandbox boundary are owned by [Authorization, Worker trust, and security](../architecture/authorization.md). This guide tells you what to do; it does not restate the normative rules.

## Isolate every Worker

Myrlet launches Harnesses in one unrestricted mode. A Harness can reach everything the Worker user can, so:

- Run each Worker in a dedicated VM or container. Myrlet provides no sandbox itself.
- Give the Worker only the repositories, mounts, network routes, and OS credentials its Tasks need.
- Do not run untrusted Tasks in a Worker that shares a host account with other sensitive work.

The boundary is owned by [Non-Invasive Harness Boundary](../architecture/authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox).

## Keep Hub and Workers on separate data roots

A Worker that uses the same `MYRLET_HOME` as a Hub is a shared-host deployment: the Hub and its Worker typically run under one OS identity, so every Harness the Worker launches can read Hub-managed files. Prefer a Worker on its own VM or Host with its own `MYRLET_HOME` for anything untrusted.

The Worker refuses to start when it finds Hub state (`hub/hub.sqlite`, `hub/hub.yaml`, `hub/hub.lock`, or `hub/artifacts/`) under its own data root and the operator has not accepted the risk. Accept it explicitly:

```bash
export MYRLET_WORKER_EXECUTION_BOUNDARY=shared
```

Set it in the Worker service environment (for example a systemd unit, or the service `environment:` in Compose). Only the exact value `shared` is accepted; an empty value is treated as unset and any other value is a configuration error. The variable is read by the Worker only.

What the guard does and does not do:

- It inspects the Worker's own data root. It does not detect a Hub on the same physical machine that uses a different data root, container, namespace, or network, and it does not prove that a Hub is running. An unreadable marker path fails startup instead of counting as "no Hub".
- It runs before the Worker connects and again in each WSS session before the connection is used, so a Hub created under the same root after startup still refuses the session with a fatal error rather than a retried connection.
- `shared` records that the operator accepts this deployment. It creates no sandbox, changes no file ownership, and gives the Worker no additional isolation; the Harness can still reach whatever the Worker user can.
- Setting `shared` on a standalone Worker with no Hub footprint changes nothing: it starts silently and prints no warning.
- `worker pair`, `worker check-config`, and the `myrlet` CLI are unaffected, so setup and diagnostics keep working before the daemon starts.

The all-in-one image (`ghcr.io/myrlet/myrlet`) always shares one data root, so its entrypoint refuses to start unless the service environment sets exactly `MYRLET_WORKER_EXECUTION_BOUNDARY=shared`. See [Deployment — Containers](deployment.md#containers). The rule is owned by [Authorization — Non-Invasive Harness Boundary](../architecture/authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox).

## Keep Admin credentials on trusted operator machines

Admin has three credential surfaces, owned by [Authorization — Admin credential lifecycle](../architecture/authorization.md#admin-credential-lifecycle):

- **Hub Local Root** is an OS capability over `$MYRLET_HOME/hub/admin.sock`, accepted only from the OS administrator (UID 0). It is used only by `myrlet … --local` commands on the Hub host (or `docker exec --user 0`), never over HTTP.
- **Admin CLI credentials** are per-device and independently revocable. Run `myrlet login` with `MYRLET_HOME` set to a trusted operator root, approve the request, and the CLI stores the credential in `$MYRLET_HOME/credentials.json` (`0600`). Never run remote `login` under a Worker/Harness identity, and never place an Admin credential in a shared Hub/Worker runtime root.
- **The shared Web login credential** is one credential per Hub: either a randomly generated Web Admin Token or an operator-chosen passphrase. The CLI derives a salted, costed verifier for a passphrase; the browser holds a separate opaque session cookie. It is created and rotated from the Hub host.

Rules for all three:

- Keep them in a separate trusted operator environment.
- Never expose them to a Worker or Harness environment. The Worker does not inject Admin credentials into Harnesses.
- Do not put them in Task prompts, commands, repository files, images, or logs.
- `MYRLET_ADMIN_TOKEN` remains an optional CLI-only override for non-interactive use; it is an ordinary revocable Admin credential and never grants Local Root.

A Worker or Owner Agent uses its Worker's credential at `$MYRLET_HOME/worker/credentials.json` and inherits the Hub-assigned tier. There is no separate Agent credential.

To recover access, use Local Root on the Hub host:

```bash
sudo env MYRLET_HOME=/var/lib/myrlet myrlet list devices --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet approve device:<request-id> --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet create password --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet create webtoken --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet revoke --all --local
```

## Use verified TLS beyond loopback

`wss://` always verifies the Hub certificate chain and hostname; there is no disable switch. For a private CA, point `hubCaFile` in `worker.yaml` at the CA bundle. Use plaintext `ws://` / `http://` only on loopback or a private container network; a non-loopback plaintext connection transmits credentials without encryption. Put a TLS reverse proxy in front of a Hub exposed beyond loopback.

## Protect the data root and files

- Set `MYRLET_HOME` to an absolute path on a local filesystem outside any Git checkout.
- Give the service account ownership and keep directories private (`0700`); Myrlet-created files are `0600` where required.
- Do not symlink the database, credentials, locks, state directories, `worker.yaml`, or Task directories.
- Myrlet fails closed on unsafe paths or modes instead of changing operator files. Fix the path or mode yourself; do not work around the check.
- Harness-written `progress.json` and `result.md` should be created with mode `0600`; the editable Hub Prompt tells the Harness how to replace them atomically.
- In the container layout the Worker home is also `MYRLET_HOME`, so operator-installed tools and native Harness configuration, authentication, and Sessions persist beside `worker/`. Myrlet ignores those paths; protect the whole volume and keep credential files owner-only. Mount a tmpfs over a tool's configuration directory when its authentication should not persist (see [Deployment — Credentials in a persistent home](deployment.md#credentials-in-a-persistent-home)).

The path and lock rules are owned by [Transport and Filesystem Safety](../architecture/authorization.md#transport-and-filesystem-safety) and [Single-instance locks](../architecture/storage.md#single-instance-locks).

## Treat captured content as sensitive

Progress, Summary, Activity, tool inputs and outputs, and the run record are untrusted text and are not redacted. They follow the Task's read scope (claimed Worker, Owner, Admin). Result Markdown is rendered by the Web UI with raw HTML disabled and no remote image loading.

- Do not put credentials or secrets in Task prompts, Prompts configured in the Hub, or Harness output you expect to be captured.
- Keep Harness Provider Credentials outside the Myrlet-owned `hub/` and `worker/` layout; Myrlet never stores or injects them. A container Worker may keep its OS home in the same volume as `MYRLET_HOME`, so those credentials can persist beside `worker/`; treat the whole volume as sensitive and keep credential files owner-only.
- Restrict Admin and Owner access accordingly; Owner and Admin can read all Task data and may see captured secrets.

## Rotate and revoke credentials

Use the complete rotation lifecycle in [Hub and Worker management — Rotate and revoke credentials](hub-worker-management.md#rotate-and-revoke-credentials). Rotation invalidates the previous credential and preserves the tier; revocation disconnects the Worker. Import the replacement only while the Worker is stopped, and never place a credential in command arguments, shell history, logs, or shared files. The rules are owned by [Pairing and Worker credentials](../architecture/authorization.md#pairing-and-worker-credentials).

## Secure the Web UI

The Web UI is served same-origin by the Hub with a restrictive CSP and authenticates with the shared Web login credential — a randomly generated Web Admin Token or an operator-chosen passphrase. The credential is submitted once through a native login form; the Hub verifies it (a passphrase against its salted, costed verifier) and issues a separate opaque browser session in the persistent HttpOnly `myrlet_admin` cookie (`SameSite=Strict`, `Secure` on HTTPS). Neither the credential nor the session enters JavaScript, browser storage, or URLs. The session lasts up to 365 days of browser persistence with no application expiry.

- Use `myrlet rotate password --local` to replace the credential with a new passphrase, or `myrlet rotate webtoken` / `myrlet rotate webtoken --local` for a new random token. Either rotation deletes every browser session immediately, so every existing cookie is rejected and must sign in again.
- `create password` and `create webtoken` are initial-only and refuse to replace an existing credential; use `rotate` for replacement.
- Logging out ends only that browser's session; it does not rotate the shared credential.
- Do not copy the credential into screenshots, shared browser profiles, or ticketing systems. V1 has no per-browser identity: every browser that logs in with the shared credential has full Admin authority.
- A passphrase is never stored in plaintext and never accepted as a command argument. Enter it twice at the terminal prompt; a mismatch or missing terminal changes nothing.

The full credential, cookie, and upgrade rules are owned by [Authorization — Single Web login credential](../architecture/authorization.md#single-web-login-credential).

## Review the trust gate and capabilities

- Keep `requireWorkerApproval` enabled unless you deliberately trust automatic enrollment. Approve only Workers you recognize.
- Publish capability names for environment constraints, not for software a Harness can install itself.
- Review Worker `roles` and `preferredRole` as soft scheduling hints only; they are not authorization.

See [Hub and Worker management](hub-worker-management.md) for the operational commands and [Worker trust and approval](../architecture/authorization.md#worker-trust-and-approval) for the policy semantics.

## Report a vulnerability

Do not use public Issues for security-sensitive reports. Follow [SECURITY.md](../../SECURITY.md) and use GitHub private vulnerability reporting.
