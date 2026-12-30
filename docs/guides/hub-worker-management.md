# Hub and Worker Management

By the end of this guide you will be able to pair and approve Workers, set permission tiers, rotate or revoke credentials, manage capability names, Spaces, and scoped Prompts, and validate `worker.yaml` scheduling changes. Exact command syntax is in the [CLI reference](../../skills/myrlet/references/cli.md). Authority for each operation is owned by [Authorization](../architecture/authorization.md); the Space model by [Spaces](../architecture/spaces.md) and the Prompt model by [Scoped Prompts and Context](../architecture/context.md).

Worker status, Spaces and Prompts are visible to global readers (`readonly`, `owner`, `admin`). A `worker`-tier credential can also discover its granted Spaces. Administration requires Admin.

## Authenticate CLI and external integrations

Ask an Admin to issue a per-device credential with `myrlet create credential [--tier admin|owner|readonly] [--label <text>]` or the Web dialog. For first access on the Hub host use `myrlet create credential --local` as root. On your trusted operator machine paste the full `<credentialId>.<secret>` at the prompt:

```bash
myrlet login --hub-url 'https://hub.example.com'
```

Login validates the credential, remembers the Hub and creates a missing private operator root (`MYRLET_HOME`, otherwise `$XDG_CONFIG_HOME/myrlet` or `$HOME/.config/myrlet`). Never share it with a Worker. Use `--tier owner` for coordination, `--tier readonly` for monitoring and `--label` to identify each integration. Webhook management needs Admin. From another Admin, use `myrlet list credentials` and `myrlet revoke credential:<credential-id>` for a lost credential.

## Pair, approve, and inspect Workers

```bash
# Admin: pass the code privately. Add --auto-approve only for this trusted pairing.
myrlet --json enroll

# Worker host: set MYRLET_HOME and MYRLET_HUB_URL, then read the code privately.
read -rs code
printf '%s\n' "$code" | myrlet pair --hub-url "$MYRLET_HUB_URL"
unset code

# Back as Admin: approve only if pending; skip for --auto-approve.
myrlet --json list workers
myrlet --json approve 'worker:<worker-id>'
myrlet --json show 'worker:<worker-id>'
```

With the default gate, a pending Worker can connect and report inventory but cannot claim or rely on implicit access to `general`. `enroll --auto-approve` approves one pairing, not future codes. See [Worker trust and approval](../architecture/authorization.md#worker-trust-and-approval).

Only if you intend to change the Hub-wide policy for subsequent pairings (Admin):

```bash
myrlet --json show policy
myrlet --json update policy --auto-approve true
```

The Web UI exposes the same policy under **Settings → Hub Configuration → Worker Approval Policy** and the same approval actions under **Settings → Spaces & Work → Manage workers**.

## Permission tiers

A Worker credential authenticates a `workerId`; the Hub assigns the server-controlled `worker` or `owner` tier. A new pairing defaults to `worker`. Only Admin may promote or demote:

```bash
myrlet --json update 'worker:<worker-id>' \
  --permission-tier owner --name 'Builder'
```

`--name` is an optional display name. It does not change the Worker identity or create an Agent credential. The full tier authority table is owned by [Principals and permission tiers](../architecture/authorization.md#principals-and-permission-tiers).

## Drain a Worker before maintenance

To take a Worker out of rotation without interrupting its current Tasks, set the Hub-side draining switch:

```bash
myrlet --json update 'worker:<worker-id>' --draining true
myrlet --json show 'worker:<worker-id>'
```

While `draining` is `true`, the Hub sends no wakeup hints and refuses new claims for that Worker; already-claimed `running` and `idle` Tasks keep executing, receiving live control, reporting, and settling normally, and other eligible Workers claim queued Tasks. `myrlet list workers` and `show worker:<id>` display the switch. Once the Worker reports zero `activeTasks`, it is safe to stop or restart it for maintenance or upgrade. Clear the switch afterward to restore new claims immediately:

```bash
myrlet --json update 'worker:<worker-id>' --draining false
```

The Hub-stored switch survives reconnect and credential rotation and resets to `false` when a revoked Worker is re-paired. It is separate from the in-process `SIGUSR1` drain described in [Operations](operations.md#drain-and-shutdown). The rule is owned by [Worker trust and approval](../architecture/authorization.md#worker-trust-and-approval).

## Rotate and revoke credentials

Rotation invalidates the previous credential immediately and closes active WSS sessions while preserving the permission tier. Revocation removes trust and disconnects the Worker. Re-pairing a revoked ID starts a fresh trust decision, resets the tier to `worker`, and clears stored inventory. Rules are owned by [Pairing and Worker credentials](../architecture/authorization.md#pairing-and-worker-credentials). Long-lived streams revalidate the original credential, so a rotated or revoked credential stops receiving events.

### Rotate a credential

1. Stop the Worker service and confirm it is no longer running. `myrlet import worker` fails closed while the Worker holds `worker/worker.lock`.
2. On the Admin host, write the rotated credential to a private file. The `umask` keeps it owner-only:
   ```bash
   umask 077
   myrlet --json rotate 'worker:<worker-id>' > /secure/worker-credentials.json
   ```
3. Transfer that file to the Worker host over an authenticated private channel.
4. Import it while the Worker is stopped:
   ```bash
   myrlet import worker --file /secure/worker-credentials.json
   rm /secure/worker-credentials.json
   ```
   `myrlet import worker --stdin` is also accepted. Never put the credential in command arguments, shell history, logs, Task data, or chat.
5. Restart the Worker and verify it reconnects:
   ```bash
   myrlet --json show 'worker:<worker-id>'
   ```
   Confirm the Worker is online and approved, and that it claims or connects normally.

### Revoke a credential

```bash
myrlet --json revoke 'worker:<worker-id>'
```

## Manage the capability list

Capabilities name environment constraints a Harness cannot remove by itself, such as container support, hardware, network reachability, or host access. The definition is owned by [Capability list](../architecture/authorization.md#capability-list); this section covers the operations.

```bash
myrlet --json list capabilities
myrlet --json create capability:gpu --description 'Host with an attached NVIDIA GPU'
myrlet --json delete capability:gpu
```

A Task's `requiredCapabilities` must name entries from this list; an unknown name is rejected. Worker `worker.yaml` capabilities are operator-chosen, and a name missing from the list is reported as `unknownCapabilities` without blocking the connection or scheduling. See [Capability list](../architecture/authorization.md#capability-list).

## Manage Spaces

A Space is a logical grouping of Tasks with an id and display name, optionally carrying one shared Prompt; it is not a filesystem workspace, sandbox, or Worker affinity.

```bash
myrlet --json list spaces
myrlet --json create space:release-1 --name 'Release 1'
myrlet --json update space:release-1 --name 'Release 1 (Q4)'
```

`general` always exists and cannot be deleted. A Space referenced by any Task, including a terminal Task, cannot be deleted. Tasks select one with `--space`; an unknown id is rejected. Deleting a Space also deletes its explicit grants and Space Prompt.

`general` grants `collaborate` to every approved Worker. Every other Space is restricted until an Admin grants a Worker `read` (discovery and full Task reads, including unredacted raw archives, but not claims or live control) or `collaborate` (claim, run, and live control).

```bash
myrlet --json update space:release-1 --grant-worker '<worker-id>' --access collaborate
myrlet --json show space:release-1 --grants
myrlet --json update space:release-1 --revoke-worker '<worker-id>'
# Optional cleanup of the unused example Space
myrlet --json delete space:release-1
```

Revoking a grant never strands a Task the Worker already claimed. See [Spaces — Worker Space grants](../architecture/spaces.md#worker-space-grants).

## Manage Prompts

There are exactly three Prompt scopes, and each holds at most one Markdown Prompt:

| Scope | Target | Applies to |
| --- | --- | --- |
| Hub | `prompt:hub` | Every Task claim. |
| Space | `prompt:space:<space-id>` | Claims for Tasks in that existing Space. |
| Worker | `prompt:worker:<worker-id>` | Claims made by that existing Worker. |

For the four-layer placement checklist, starter templates, and functional Role blueprints, see [Prompt and Role Architecture](prompt-and-role-architecture.md).

Keep the source files in your own layout; one file per scope is simplest. A recommended tree:

```text
prompts/
├── myrlet.md            # hub
├── spaces/
│   ├── general.md       # space:general
│   └── homelab.md       # space:homelab
└── workers/
    └── ABCDEFGHJKMNPQRT.md         # worker:ABCDEFGHJKMNPQRT
```

Publish each file with `update` (which creates the Prompt when absent and replaces it otherwise), then read or delete it:

```bash
myrlet --json list prompts
myrlet --json update prompt:hub --file prompts/myrlet.md
myrlet --json update prompt:space:homelab --file prompts/spaces/homelab.md
myrlet --json show prompt:space:homelab
myrlet --json delete 'prompt:worker:<worker-id>'
```

- A fresh Hub starts with an editable Hub Prompt labeled **Myrlet default**. `myrlet show prompt:hub` prints that exact stored text; `--json` reports `isDefault`. Editing it changes the label to **Customized**. Restarting or upgrading preserves the edit.
- A new Space, including `general`, and a newly enrolled Worker start with an empty Prompt. The Web editor shows a scope-specific hint, but the hint is not stored or sent to a Harness. Use `update prompt:<id>` to add the first text.
- A scope or named key has one optional slot, so there is no separate create command; `update prompt:<id>` both creates and replaces.
- The Space or Worker must already exist for a scoped ID; a named key needs no target resource. A reserved or malformed Prompt ID or invalid text is rejected; an unconfigured Prompt or key reads or deletes as not found.
- Deleting the Hub Prompt leaves it empty: a restart does not restore the default or substitute hidden text. Existing installations are not auto-merged with the default; their current Prompts are preserved.
- Prompt text is UTF-8 Markdown up to 64 KiB and must not contain secrets; it is execution context readable by the Harness, not a security boundary. These rules and the exact field bounds are owned by [Scoped Prompts and Context](../architecture/context.md#scoped-prompts); this guide does not restate them.

### Named Prompts

For reusable instructions an Owner chooses explicitly, store an independent key → Markdown Prompt. Keys match `[a-z0-9][a-z0-9._-]{0,63}` (at most 64 characters) and cannot be the reserved words `hub`, `space`, or `worker`; malformed scoped IDs are rejected. Named Prompts need no Space or Worker target, use the same Admin-only writes and global reads, and reuse `list`, `show`, `update`, and `delete`:

```bash
myrlet update prompt:review --file review.md
myrlet show prompt:review
myrlet submit --title 'Review PR #123' --prompt "$(myrlet show prompt:review)"
```

Named Prompts are not a fourth claim scope. Their text can enter `myrlet context` through the Task prompt: copy it explicitly, or submit with a Role whose `promptKey` names it. Changes affect later submissions, not existing Tasks. The Web editor manages scoped Prompts. See [Named Prompts](../architecture/context.md#named-prompts).

The first committed claim snapshots the three scoped Prompt texts together with the Task definition and stores them on the Task for the life of the claim, across every Round; editing or deleting a Prompt changes only future claims. The claim then returns the complete Context through `myrlet context <task-id>`. Skills are no longer stored by the Hub: install a Skill, including the shipped Myrlet Agent Skill, natively in each Harness. See [Scoped Prompts and Context](../architecture/context.md#removed-catalog-and-skills).

## Worker configuration

For this example, first configure the named `dsh` adapter as in [Harness setup](harness-setup.md). `--add-executor acp:dsh` alone sets an alias, not the executable or arguments; it would look for `acp` on PATH. To update an **existing** adapter:

```bash
myrlet show worker-config
myrlet update worker-config --set-executor-models dsh=deepseek-chat
myrlet check config
```

`myrlet update worker-config` changes only reloadable inventory fields (`slots`, `capabilities`, `executors`, and `models`), runs the same structural validation and Executable preflight as `myrlet check config`, and atomically replaces the file with private permissions while preserving `hub`, `hubCaFile`, and `shutdownTimeoutMs`; invalid input leaves the existing file unchanged. Reloadable inventory and executor settings apply on `SIGHUP` without interrupting live Tasks; changes to `hub`, `hubCaFile`, or `shutdownTimeoutMs` still require editing the file and draining and restarting the Worker. See [Reload Worker configuration](operations.md#reload-worker-configuration).
