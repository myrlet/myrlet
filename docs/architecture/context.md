# Scoped Prompts and Context

Every Task needs at most three reusable instructions besides its own goal: one for the Hub, one for its Space, and one for the claiming Worker. Myrlet stores each as one optional Markdown Prompt, captures the three at the first committed claim, and returns them together with the Task in one local `myrlet context <task-id>` call. Routing roles and authorization remain independent of Prompt text.

## Scoped Prompts

There are exactly three independent Prompt scopes. Each scope holds **at most one** Prompt.

| Scope | Prompt ID | Prompt name | Applies to | Typical content |
| --- | --- | --- | --- | --- |
| Hub | `hub` | `myrlet` | Every Task claim. | Global Myrlet usage, collaboration, progress, and delivery behavior. |
| Space | `space:<spaceId>` | the Space `id` | Claims for Tasks in that existing [Space](spaces.md). | Business or project context, workflows, quality conventions, authoritative document references. |
| Worker | `worker:<workerId>` | the canonical `workerId` | Claims made by that existing Worker. | Execution environment, tools, paths, and constraints. |

- The Prompt ID is derived from the scope and the canonical resource ID; there is no separate Prompt UUID, revision, content hash, or display label in the identity. A mutable Space or Worker display `name` never appears in a Prompt ID.
- Scopes are independent namespaces. The Hub Prompt `myrlet`, a Space `myrlet`, and a Worker whose display name is `myrlet` are all legal together. There is no inheritance, override, ordering, binding, or cross-scope deduplication: each scope contributes its own text, verbatim, in its own Context section.
- Prompt text is UTF-8 Markdown of 1 byte to 64 KiB, not whitespace-only, and contains no NUL. Prompts must not contain credentials or secrets; they are execution context readable by the Harness. A Prompt is not a security boundary.
- An operator may keep the source files in any layout. The recommended layout is one file per scope with no manifest, front matter, or template engine:

```text
prompts/
├── myrlet.md            # hub
├── spaces/
│   ├── general.md       # space:general
│   └── homelab.md       # space:homelab
└── workers/
    └── wkr_….md         # worker:wkr_…
```

### Hub default and empty scopes

A fresh Hub database initializes the Hub Prompt before any Task can be claimed. The stored row contains the shipped Myrlet default, which teaches a Harness how to read the Task facts, report truthful Progress when the plan or an estimate changes, sync that report through the Worker, hand back a Result and Deliverables, and finish. The Web Prompts editor labels text equal to the shipped template as **Myrlet default**; after any edit the same scope is labeled **Customized**. `GET /v1/prompts` and `GET /v1/prompts/{id}` expose that derived `isDefault` boolean, and `myrlet show prompt:hub` reads the same stored text. The Hub computes the label from the shipped template and the effective row; it stores no second copy and has no hidden fallback.

The initial `general` Space, every newly created Space, and every newly enrolled Worker start with no Prompt row. Their Web editors show a scope-specific empty-state hint only. The hint is UI help: it is never stored, included in a claim snapshot, or sent to a Harness. An absent row is the complete representation of an empty scope.

- `list prompts` omits an empty scope; reading or deleting it is `404 NotFound`. `update prompt:<scope> --file` creates the row on its first write. Writes remain nonblank.
- Deleting the Hub Prompt removes its row. A later Hub restart, repeated initialization, or upgrade does not recreate or silently substitute the shipped default; the Hub section is empty until an operator writes it.
- An existing Hub database is never auto-merged with the shipped template. Startup preserves every existing Prompt row, including a customized Hub Prompt. If an existing database has no Hub row, it remains empty; the operator can inspect the shipped template in a fresh installation or write equivalent guidance through the supported CLI and Web operations.

### Storage

The Hub SQLite `prompts` table is the only authoritative copy of current Prompt text: one row per configured scope (`id`, `text`, timestamps). An absent row means the scope has no Prompt. Source files are operator inputs that the CLI reads with `--file`; the Hub never reads, watches, or writes them. Deleting a Space deletes its Space Prompt in the same transaction. Workers are revoked rather than deleted, so a Worker Prompt remains until an Admin deletes it.

### Management

Reads require an Owner or Admin global reader; every write requires Admin.

| Operation | CLI | Hub API |
| --- | --- | --- |
| List configured Prompts | `myrlet list prompts` | `GET /v1/prompts` |
| Read one Prompt | `myrlet show prompt:hub` | `GET /v1/prompts/hub` |
| Create or replace one Prompt | `myrlet update prompt:space:homelab --file prompts/spaces/homelab.md` | `PUT /v1/prompts/space:homelab` with `{ "text": "…" }` |
| Delete one Prompt | `myrlet delete prompt:worker:wkr_…` | `DELETE /v1/prompts/worker:wkr_…` |

- A scope has one optional Prompt slot, so setting it is one operation: `update` (`PUT`) creates the Prompt when absent and replaces it otherwise. There is no separate Prompt create command.
- The list returns configured Prompts only, id-ordered, as metadata (`id`, `name`, UTF-8 `byteLength`, `isDefault`, timestamps). Reading or writing returns the full Prompt (`id`, `name`, `text`, `isDefault`, timestamps).
- A malformed Prompt ID or invalid text is `400 InvalidInput`. A `space:` or `worker:` scope whose Space or Worker does not exist, reading an unconfigured Prompt, and deleting an unconfigured Prompt are `404 NotFound`.

## Claim snapshot

The **first committed claim** reads the Hub Prompt, the Task's Space Prompt, and the claiming Worker's Prompt and stores them as one snapshot on the Task row (`claimed_context_json`) in the same single-writer transaction as the claim. The snapshot records `spaceId`, `workerId`, and the three optional texts; their scope IDs follow from those identifiers. Editing or deleting a Prompt changes what a future first claim receives; it never changes an existing claim. A Task's own definition cannot change after its claim, so the snapshot together with the claimed definition is the complete, immutable Hub-side input to its Context.

A replayed claim for the same Task, Worker, and Slot returns the stored snapshot byte for byte. The snapshot is a private claim artifact: it is absent from Task reads, Task lists, the Global Snapshot, Worker inventory, and SSE payloads. It contains no credentials.

**Budget.** Before writing any claim field, the Hub measures the serialized snapshot plus the serialized `TaskDefinition` with `serde_json`. The fixed bound is **192 KiB** ([Fixed constants](storage.md#fixed-constants)). A larger Context leaves the Task `queued` and unclaimed and returns `409 ContextSnapshotTooLarge` with the measured size and limit, so an Admin can shorten a Prompt or the Task can be edited. The Worker treats this as a definite refusal, not a lost claim race, and logs the Task ID with the size and limit; the Hub logs it once and stops hinting that Task to that Worker while a fresh measurement still exceeds the bound, then hints it again on the first wakeup pass after the Context fits. The bound leaves room for the Worker-local facts below within the 256 KiB local reply.

The Worker stores the snapshot and the claimed `TaskDefinition` in the Task's `task.json` in the same durable registration that precedes Harness submission. Before launching the Harness it renders the complete Context once; if the reply cannot fit the local reply bound, the Task follows the ordinary [post-registration start failure](worker-protocol.md#wakeup-and-claim) path with an explicit diagnostic instead of starting a Harness that cannot read its Context. An interrupted handoff recovers the same snapshot through claim replay, and the at-most-once submission rule still applies.

## Context

```sh
myrlet context <task-id>
```

This is the one mandatory Context read for a Harness starting a Task. It uses the [execution-local](platform.md#execution-local-cli-commands) control socket, reads only the registered Task's `task.json`, and never contacts the Hub or needs a Hub credential. It therefore works while the Hub is unreachable and after a Worker restart, and returns the same Prompt texts for the life of the Task.

The default output is Markdown with four top-level sections in this fixed order:

```markdown
# Hub

{Hub Prompt, verbatim}

# Space

{Space Prompt, verbatim}

# Worker

{Worker Prompt, verbatim}

# Task

{Task information}
```

- Prompt texts appear byte for byte. An absent optional Prompt renders as one line naming the scope (for example `_No Space Prompt is set for space:general._`), so every section is always present.
- The **Task** section lists the Task ID, title, Space, claiming Worker, parent, source, dependencies, and tags when present, plus `execution.timeoutSeconds` as a `- Timeout: <seconds> s` fact line, then the original Task `prompt` verbatim, then `input`, `expectedOutput` (pretty-printed JSON), `externalReferences`, non-empty `metadata`, and non-empty `execution.parameters` (pretty-printed JSON, preserved structurally) when present. It ends with `## Execution facts`, containing only the Worker-owned Task directory and absolute Progress and Result paths. The Task section adds no behavioral policy, reporting sentence, Deliverable command, or other hidden instruction. Reusable behavior belongs exclusively to the three scoped Prompt texts.
- `myrlet --json context <task-id>` prints one `LocalReply` whose `context` object has `taskId`, `hub`, `space`, and `worker` sections (`id`, `name`, `prompt` or `null`) and a `task` object (`definition`, `taskDirectory`, `progressFile`, `resultFile`, `runtimeFacts`). JSON carries the complete claimed `TaskDefinition` in `task.definition`; the Markdown is its Harness rendering. The Markdown includes every Harness-relevant field — relationships, classification, `title`, `prompt`, `input`, `expectedOutput`, `externalReferences`, `metadata`, `execution.timeoutSeconds`, and `execution.parameters` — and omits Hub routing/scheduling and submitter bookkeeping fields: `routing`, `execution.preferredModel` (the Worker already passes it as the native model flag), and `clientRef`. Those omitted fields remain available with `--json`.
- There is no index, pagination, cursor, second mandatory read, or truncation. The complete serialized reply must fit the 256 KiB local reply bound; a Context that does not fit is rejected explicitly with its size and the limit, never returned in part. A Task ID the Worker never registered is rejected locally.

### Inline delivery

One tool call is the target. Harnesses apply their own inline limits to command output, measured on the supported versions: Claude Code shows about 30,000 characters inline and above that saves the full output to a file with a 2 KB preview; Codex keeps about 10,000 tokens and marks the elided middle; Pi shows the last 50 KB and saves the full output to a file. Each marks clipping explicitly. Keep the three Prompts and the Task concise — about 24 KiB of rendered Context in total — so all supported Harnesses receive the complete Context inline in one call. Larger Contexts up to the fixed bound remain complete and readable through the Harness's own saved output, but may cost the Harness an extra read.

## Removed Catalog and Skills

The named Prompt catalog, the Skill catalog, ordered bindings, and paged Context reads are removed. A redesign of reusable Catalog or Skill content is deferred; until then Myrlet stores no Skill content. Harnesses own their skills: install a skill, including the shipped [Myrlet Agent Skill](../../skills/myrlet/SKILL.md), through each Harness's native mechanism, or fold the guidance a Task needs into the relevant scoped Prompt.

Operator content is never silently discarded. A Hub database created before this cutover is neither rewritten nor deleted: the Hub refuses to start on it ([Storage — Schema cutover](storage.md#schema-cutover)). Before upgrading, export the effective content with the previous CLI (`myrlet prompts read <name>`, `myrlet skills read <name>`, `myrlet bindings show <scope>`), start the new Hub from a fresh `hub.sqlite`, move each Worker's pre-cutover `worker/tasks/` aside (the Worker refuses to load old `task.json` records), and write one Prompt per scope with `myrlet update prompt:<scope> --file <path>`.

## Non-goals

No Prompt revision history, template engine, inheritance, override, ordered Prompt lists, content-based deduplication, automatic Prompt injection, token-budget manager, Skill catalog, binding abstraction, or Hub-side rendering. The snapshot introduces no automatic script execution, new permission, new Task state, or live Hub dependency for Harness reads. Existing authorization, private local storage, and safe-path rules still apply.
