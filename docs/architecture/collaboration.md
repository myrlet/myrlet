# Space Collaboration, Roles, and Coordinator Documents

> **Status: Shipped architecture contract.**
>
> This chapter owns the normative design for three closely related Space-level capabilities: [#389](https://github.com/myrlet/myrlet/issues/389) (Roles & handles), [#386](https://github.com/myrlet/myrlet/issues/386) (Space Chat & unified `messages`), and [#391](https://github.com/myrlet/myrlet/issues/391) (Coordinator-only Hub Memory, Space Memory, and Space Board). Their commands, routes, and tables are the current shipped contract; [Hub API](hub-api.md) and the [CLI reference](../../skills/myrlet/references/cli.md) remain the wire and command references.

## Roles and Readable Handles

Implemented: [#389](https://github.com/myrlet/myrlet/issues/389).

### Meaning of Role

**Role** means a static **Task Blueprint / Profile**, never a Worker attribute or soft-routing preference.

### Model: `Named Prompt → Role → Task Instance`

A **Role** is a static, Hub-stored Task creation template that bundles reusable submission defaults so operators and Owners can instantiate or scale standing roles (for example, a PR reviewer or engineering developer) in one command without repeating routing, executor, model, completion policy, and prompt flags:

| Field | Meaning |
| --- | --- |
| `name` | Canonical slug primary key (e.g., `pr-reviewer`, `rust-dev`). |
| `description` | Optional human-readable summary. |
| `promptKey` | Optional reference to an independent [Named Prompt](context.md#scoped-prompts) in `prompts` (e.g., `review-web`). |
| `spaceId` | Optional default Space (`spaces.id`). |
| `priority` | Optional default claim `TaskPriority` (`high`, `normal`, `low`; default `normal`) applied at submit time when the Task omits `priority`. |
| `tags` | Default tags merged at submit time (automatically includes `role:<name>`). |
| `routing` | Default `TaskRouting` (`requiredCapabilities`, `preferredWorkerId`, `preferredExecutorKind`, `preferredExecutorName`), plus `execution.preferredModel`. |
| `execution` | Default `TaskExecution` (`completionPolicy`, `timeoutSeconds`). |

- **Submit-time resolution only:** When a Task is submitted with `role`, Hub fills omitted fields from the Role and composes the Task prompt from `promptKey` plus any task-specific prompt body. Once created, the Task is an ordinary Task with its own immutable snapshot; later edits or deletion of the Role affect only newly submitted Tasks and never mutate existing Tasks.
- **Authorization & validation:** Admin owns Role create/update/delete; global readers may read Roles. If `promptKey` is set, Hub verifies that the referenced Named Prompt exists on Role write and at submit time (rejecting missing keys with `400 InvalidInput`).
- **No reconciler or replica manager:** Roles never manage replica counts, auto-respawn Tasks on Worker restart, or perform Hub-side stateful load balancing across instances. Scaling capacity simply submits another Task from the same Role.

### Readable Task Handles

- `TaskDefinition` and `tasks` gain an optional `handle` (1–32 lowercase ASCII characters `[a-z0-9-]`, starting and ending with an alphanumeric character, e.g., `review-a`, `pr-reviewer-1`).
- Reserved routing names — `owner`, `admin`, `all`, and `task` — are rejected with `400 InvalidInput` so no Task handle can shadow `@owner`, `@admin`, or `@task:<id>` routing.
- Uniqueness is enforced per Space across **non-terminal** Tasks only (`WHERE handle IS NOT NULL AND status NOT IN ('finished', 'failed', 'cancelled')`), so a handle may be cleanly reused once its prior Task finishes, fails, or is cancelled.
- Handles provide human- and Agent-friendly addressing in Space Chat without replacing canonical 16-character `taskId` values as the durable identity.

## Space Chat and Unified `messages`

Implemented: [#386](https://github.com/myrlet/myrlet/issues/386).

### Single Source of Truth (Zero Dual-Write)

Rather than adding a second message table beside `inbox_messages`, `inbox_messages` evolves into one unified **`messages`** table (`msg_...` IDs) with two filtered views:

| View | Filter | Audience |
| --- | --- | --- |
| **Space Chat** | `WHERE space_id = ? AND visibility = 'space'` | Global readers and Workers with `read` / `collaborate` on that Space. |
| **Shared Inbox** | `WHERE in_inbox = 1` | Global readers (unchanged from [Authorization — Inbox authority](authorization.md#inbox-authority)). |

Key additions on `messages`:
- `space_id` (`NOT NULL REFERENCES spaces(id) ON DELETE CASCADE`)
- `sender_kind` (`'task' | 'owner' | 'admin'`):
  - `'task'`: requires both `task_id` and `sender_worker_id` (verified active claim on `task_id` inside `space_id`);
  - `'owner'`: standalone `owner`-tier Worker posting to a Space (`sender_worker_id IS NOT NULL`, `task_id IS NULL`);
  - `'admin'`: An API global writer or Web Admin posting to a Space (`task_id IS NULL`, `sender_worker_id IS NULL`).
- `mentions_json` and `deliveries_json` (per-mention receipt: `appended`, `skipped_finished`, `inbox`, `attention`, `rate_limited`, `rejected`, plus optional `requestId`)
- `in_inbox` (`0 | 1`) and `visibility` (`'space' | 'inbox_only'`, default `'space'`). Consistent with [Authorization — Inbox authority](authorization.md#inbox-authority), Admin and standalone Owner posts to Space Chat remain `in_inbox = 0` and never create Inbox entries on a Worker's behalf.
- `inbox_answers` keeps its foreign key to `messages(id)` unchanged, so `#353` one-shot decision responses work seamlessly for Task-originated `@owner` messages posted in Space Chat.

### Three Hard Routing Rules

Mention parsing is deterministic over `@task:<id>`, `@role:<name>`, `@<handle>`, `@owner`, and `@admin`, ignoring fenced code blocks and inline backtick spans; `@all` is rejected, repeated identical targets are deduplicated, and one message accepts at most five unique targets.

1. **No `@mention`:** No Task is nudged (`deliveries = []`). A plain notice stays on the timeline only; a Task decision request also enters the Inbox (`in_inbox = 1`). **`@all` / broadcast is explicitly excluded** to prevent broadcast storms and runaway token spend.
2. **Task target (`@task:<id>`, `@role:<name>`, or `@<handle>`):** Resolves the target Task within the same Space.
   - `@task:<id>` names one Task; `@<handle>` names the Space's non-terminal Task with that handle. `@role:<name>` resolves to the Space's live Task belonging to that Role — only `running` and `idle` Tasks qualify, and when several qualify the most recently updated live Task wins (ties: newest `created_at_ms`, then highest `taskId`). With no qualifying live Task, the receipt is `rejected`.
   - If a resolved Task is `finished`, `failed`, or `cancelled`, records `skipped_finished` without failing the post.
   - If the target is live (`starting`, `running`, `idle`, `closing`), applies a lightweight anti-ping-pong rate guard and forwards through the existing `control_relay` `append` path — waking the live Task and starting its next Round when it is idle — with deterministic `requestId = chat_<msg_id>_<target_id>` and a Hub-verified provenance header (`[from task:<id> (@<handle>)]`).
3. **`@owner` / `@admin` (Owner attention / Inbox projection):** For a Task sender, sets `in_inbox = 1` on the same row with delivery outcome `inbox`. A standalone Admin or Owner-tier post keeps `in_inbox = 0` and records outcome `attention` as a global Owner attention signal rather than `rejected`; the committed row still surfaces through Owner attention polling and the existing `inbox.changed` SSE hint. Preserves [#326](https://github.com/myrlet/myrlet/issues/326) (no automatic Owner process wake-up) and [#353](https://github.com/myrlet/myrlet/issues/353) (no threaded Inbox chat; optional one-shot decision/answer).

### Guardrails and Owner Context Reduction

- **No automatic full-history injection:** A mentioned Task receives only the specific message that mentioned it. Reading recent Space Chat history is an explicit, bounded read (`GET /v1/spaces/{id}/messages?limit=N&before=...`, default 20, max 50).
- **Task sender provenance:** Task-originated posts require an active Worker claim on `task_id` and Space `collaborate` authority, matching [#342](https://github.com/myrlet/myrlet/pull/342).
- **Low-noise Owner coordination:** Routine peer handoffs (e.g., Dev ↔ Reviewer `[review-requested]`, `[changes-requested]`, `[approved]`) and autonomous `auto` DAG progress stay in Space Chat without `@owner`, keeping them out of the shared Inbox. Only escalation events (`[merged]`, `[blocked]`, `[partial]`, `[decision-needed]`, hard failures) mention `@owner` so an online Owner can run `myrlet --json watch --until attention --space <id> --timeout 300` instead of waking on every fleet Round settlement. The attention wait wakes only on explicit `@owner`/`@admin` Space Chat mentions, new unread or pending-decision Inbox messages, a Task entering `failed`, an approved Worker going offline, or a new pending Worker awaiting approval; routine Task `running`/`idle`/`finished` transitions and peer Space Chat chatter without `@owner`/`@admin` never wake it. Existing `--until settled`, `--until inbox`, and `--until any` waits keep their behavior.

## Coordinator-Only Memory and Space Board

Implemented: [#391](https://github.com/myrlet/myrlet/issues/391).

### Three Fixed Markdown Slots

To keep living project views and cross-session Owner continuity inside Hub without building a multi-page Wiki or tying Hub to any single domain (coding, writing, research, ops), Hub provides three fixed, bounded Markdown document slots (`≤ 64 KiB` UTF-8 each):

| Slot ID | Scope | Purpose |
| --- | --- | --- |
| `hub:memory` | Hub-wide (`space_id IS NULL`) | Cross-Space coordinator memory, operational observations, and Owner continuity across sessions/machines. |
| `space:<id>:board` | Per-Space | One living Markdown status/overview board per Space (first-class Space Dashboard view). |
| `space:<id>:memory` | Per-Space | Distilled long-term Space decisions, facts, and lessons (not raw execution logs). |

### Authorization, Optimistic Locking, and 5-Revision History

- **Coordinator documents:** Reads require a global reader; writes require a global writer (authorized before DB lookup to avoid 403/404 existence oracles). Ordinary execution Workers receive `403 Forbidden`, and these documents are **never** auto-injected into Task Context.
- **Optimistic locking & missing-Space semantics:** `GET /v1/documents/{id}` returns `404 NotFound` when the referenced Space does not exist; for an existing Space whose slot has not been written yet (or uninitialized `hub:memory`), it returns `revision: 0` with empty Markdown. `PUT /v1/documents/{id}` requires `expectedRevision` (`0` for first write) and returns `409 Conflict` with the current revision on mismatch so concurrent coordinator edits never silently overwrite each other.
- **Bounded 5-revision rollback:** Inside the same SQLite write transaction, the previous revision (when present) is archived into `document_revisions` and pruned to retain at most the **5 most recent prior revisions** per document (`GET /v1/documents/{id}/revisions`).
- **Lifecycle & wakeup hygiene:** Space-scoped documents cascade-delete with their Space (`ON DELETE CASCADE`). Document writes never invalidate Worker claim refusals.

## Explicit Non-Goals

- No Worker-to-Worker mailboxes (all addressing is Task-level or shared Inbox).
- No `@all` or implicit Space-wide broadcast wake-ups.
- No Hub-managed Role replica pools, auto-respawn reconcilers, or stateful load balancing.
- No multi-page Space Wiki, arbitrary file trees, or automatic injection of Board/Memory into ordinary Tasks.
