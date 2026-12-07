# Hub and Worker Management

This guide covers the Admin and Owner operations that keep a Myrlet fleet usable: pairing, approval, permission tiers, credential rotation, capability names, logical Workspaces, and prompt/skill catalogs. Exact command syntax is in the [CLI reference](../../skills/myrlet/references/cli.md). Authority for each operation is owned by [Authorization](../architecture/authorization.md); the catalog models by [Workspaces](../architecture/workspaces.md) and [Prompt and Skill Context](../architecture/context.md).

Most write operations require an Admin credential. Reads of Worker status, Workspaces, and catalogs are available to Owner and Admin unless noted.

## Authenticate as Admin

On the operator machine, obtain a per-device Admin CLI credential once:

```bash
export MYRLET_HUB_URL='https://hub.example.com'
export MYRLET_HOME="$HOME/.local/share/myrlet"   # trusted operator root; login writes here
install -d -m 0700 "$MYRLET_HOME"
myrlet auth login
```

`myrlet auth login` needs `MYRLET_HOME` because it writes `$MYRLET_HOME/credentials.json` (`0600`); without it the command exits with a usage error. Never point that root at a Worker or Harness environment. Approve the printed request from an existing Admin CLI, the Web UI, or, for the first Admin, on the Hub host with `sudo env MYRLET_HOME=/var/lib/myrlet myrlet auth local devices approve <request-id>`. The credential is bound to the Hub's `hubId` and origin. To revoke a lost device, list and revoke it from another Admin: `myrlet auth devices list` and `myrlet auth devices revoke <credential-id>`.

## Pair, approve, and inspect Workers

```bash
# Issue a one-time code (deliver it privately)
myrlet --json workers enroll

# On the Worker host
printf '%s\n' "$code" | worker pair --hub-url "$MYRLET_HUB_URL"

# Approve the pending Worker
myrlet --json workers list
myrlet --json workers approve '<worker-id>'
myrlet --json workers show '<worker-id>'
```

The approval gate (`requireWorkerApproval`) is on by default. A pending Worker connects, reports its inventory, and can read, but claims nothing. Approval affects later decisions and never acts retroactively on a committed claim. The gate semantics are owned by [Worker trust and approval](../architecture/authorization.md#worker-trust-and-approval).

To change the default for later pairings:

```bash
myrlet --json policy show
myrlet --json policy set --auto-approve true
```

The Web UI exposes the same policy under **Settings → Security & Trust** and the same approval actions on the Workers page.

## Permission tiers

A Worker credential authenticates a `workerId`; the Hub assigns the server-controlled `worker` or `owner` tier. A new pairing defaults to `worker`. Only Admin may promote or demote:

```bash
myrlet --json workers update '<worker-id>' \
  --permission-tier owner --name 'Builder' --role coding
```

`--name` is an optional display name; `roles` feed only the soft `preferredRole` match. Neither changes the Worker identity or creates an Agent credential. The full tier authority table is owned by [Principals and permission tiers](../architecture/authorization.md#principals-and-permission-tiers).

## Rotate and revoke credentials

Rotation invalidates the previous credential immediately and closes active WSS sessions while preserving the permission tier. Revocation removes trust and disconnects the Worker. Re-pairing a revoked ID starts a fresh trust decision, resets the tier to `worker`, and clears stored inventory. Rules are owned by [Pairing and Worker credentials](../architecture/authorization.md#pairing-and-worker-credentials). Long-lived streams revalidate the original credential, so a rotated or revoked credential stops receiving events.

### Rotate a credential

1. Stop the Worker service and confirm it is no longer running. `credential-import` fails closed while the Worker holds `worker/worker.lock`.
2. On the Admin host, write the rotated credential to a private file. The `umask` keeps it owner-only:
   ```bash
   umask 077
   myrlet --json workers rotate '<worker-id>' > /secure/worker-credentials.json
   ```
3. Transfer that file to the Worker host over an authenticated private channel.
4. Import it while the Worker is stopped:
   ```bash
   worker credential-import --file /secure/worker-credentials.json
   rm /secure/worker-credentials.json
   ```
   `credential-import --stdin` is also accepted. Never put the credential in command arguments, shell history, logs, Task data, or chat.
5. Restart the Worker and verify it reconnects:
   ```bash
   myrlet --json workers show '<worker-id>'
   ```
   Confirm the Worker is online and approved, and that it claims or connects normally.

### Revoke a credential

```bash
myrlet --json workers revoke '<worker-id>'
```

## Manage the capability list

Capabilities name environment constraints a Harness cannot remove by itself, such as container support, hardware, network reachability, or host access. The definition is owned by [Capability list](../architecture/authorization.md#capability-list); this section covers the operations.

```bash
myrlet --json capabilities list
myrlet --json capabilities add gpu --description 'Host with an attached NVIDIA GPU'
myrlet --json capabilities remove gpu
```

A Task's `requiredCapabilities` must name entries from this list; an unknown name is rejected. Worker `worker.yaml` capabilities are operator-chosen, and a name missing from the list is reported as `unknownCapabilities` without blocking the connection or scheduling. See [Capability list](../architecture/authorization.md#capability-list).

## Manage Workspaces

A Workspace is a logical grouping of Tasks with an id and display name; it is not a filesystem workspace, sandbox, Worker affinity, or prompt catalog.

```bash
myrlet --json workspaces list
myrlet --json workspaces add release-1 --name 'Release 1'
myrlet --json workspaces update release-1 --name 'Release 1 (Q4)'
myrlet --json workspaces remove release-1
```

`general` always exists and cannot be deleted. A Workspace referenced by any Task, including a terminal Task, cannot be deleted. Tasks select one with `--workspace`; an unknown id is rejected. See [Workspaces](../architecture/workspaces.md).

## Publish prompts and skills

Prompts are named instruction texts. Skills are named directories with a `SKILL.md` entry point and relative references or assets. Both are Hub data, separate from Task goals and from Harness-local skills.

```bash
myrlet --json prompts list
myrlet --json prompts read review
myrlet --json prompts put review --file review.md

myrlet --json skills list
myrlet --json skills read review
myrlet --json skills put review ./review
```

Skill publication replaces the whole directory atomically and must include `SKILL.md`. Symlinks and non-UTF-8 files are rejected.

## Bind prompts and skills by scope

A binding attaches ordered prompt names and a skill set to one of three scopes:

| Scope | Applies to |
| --- | --- |
| `hub` | Every Task claim. |
| `workspace:<id>` | Claims for Tasks in that Workspace. |
| `worker:<id>` | Claims made by that Worker. |

```bash
myrlet --json bindings show workspace:release-1
myrlet --json bindings set workspace:release-1 --prompt review --skill review
```

The first committed claim resolves Hub, Workspace, then Worker and stores an immutable snapshot on the Task. Editing a catalog changes future claims, not an existing one. The snapshot budget, duplicate-name rules, and local read commands are owned by [Prompt and Skill Context](../architecture/context.md).

## Worker configuration

Scheduling inventory (`slots`, `capabilities`, `executors`, and each Executor's advisory `models`) lives in `worker.yaml`, not in the Hub. Validate changes with `worker check-config`; a valid scheduling change reconnects the Worker and applies immediately. See [`worker.yaml`](../architecture/storage.md#workeryaml) and [Scheduling-change reload](../architecture/worker-protocol.md#scheduling-change-reload).
