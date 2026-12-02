# Workspaces

A **Workspace** is a persistent, logical grouping of Tasks with a stable identifier, a display name, and an optional reusable prompt. It is not a filesystem workspace, Git worktree, Harness Session, sandbox, security boundary, or Worker affinity.

Tasks reference exactly one Workspace through `workspaceId`. The default Workspace is `general`, which always exists and cannot be deleted. `tags` remain a separate, independent Task field.

## Model

| Field | Meaning |
| --- | --- |
| `id` | Stable identifier. ASCII token of 1–64 characters: ASCII alphanumerics and `.`, `_`, `:`, `+`, `-`. The exact values `.` and `..` are rejected because they cannot round-trip as one URL path segment. Immutable. |
| `name` | Operator-facing display name, nonblank, at most 128 characters. Not unique. |
| `prompt` | Optional reusable execution context, nonblank when present, at most 64 KiB of UTF-8, and never containing NUL. Captured by the claiming Worker; read by the Harness on demand. |
| `createdAtMs` / `updatedAtMs` | Hub-owned timestamps. |

A Workspace prompt is context, never a Task definition field. It must not contain secrets or credentials: the Harness can read it locally for the claimed Task. It is not copied into the startup prompt or Activity `seq 0` (see [Harness integration — Startup prompt](harness-integration.md#startup-prompt)).

## Task reference

- `TaskDefinition.workspaceId` names an existing Workspace; an absent field defaults to `general`.
- Task create, pending edit, and Bundle import reject an unknown `workspaceId` with `400 InvalidInput`. The reference is checked inside the same SQLite write that stores the Task.
- A Workspace referenced by any Task, terminal or not, is **in use** and cannot be deleted.
- Task list accepts a `workspaceId` exact-match filter. Snapshot, Task Bundle, and Task reads expose the Task's `workspaceId`; they never expose a Workspace prompt.
- Changing a Task's Workspace affects only that Task. It does not move the Task Tree, rewrite children, or alter dependencies.

## Authorization and routes

The Workspace catalog is Hub data, not Worker inventory.

| Method & Path | Authorization | Purpose |
| --- | --- | --- |
| `GET /v1/workspaces` | Owner/Admin global reader | Whole catalog, id-ordered. |
| `GET /v1/workspaces/{id}` | Owner/Admin global reader | One catalog entry. |
| `POST /v1/workspaces` | Admin only | Create `{ id, name, prompt? }`; duplicate id is `409 WorkspaceExists`. |
| `PATCH /v1/workspaces/{id}` | Admin only | Update any present `name` and/or `prompt`; an explicit `null` prompt clears it. |
| `DELETE /v1/workspaces/{id}` | Admin only | Delete an unreferenced Workspace. `general` returns `409 WorkspaceProtected`; a referenced Workspace returns `409 WorkspaceInUse`. |

Every change appends one `workspace.changed { id, removed }` event. Request validation is enforced at the storage interface, so no direct store caller can bypass the id, name, or prompt rules. The catalog read exposes prompts to Owner/Admin.

The **first committed claim captures** the applicable prompt on the Task row in the same transaction as the claim. A replayed claim returns that captured value — including a captured `null` — even if an Admin has since edited or cleared the Workspace. The claiming Worker persists the returned value together with its local Worker prompt in `task.json`, so `myrlet --json context show <task-id>` returns the same claim-scoped context during execution and after Worker restart. The effective execution context of a claimed Task never changes mid-handoff. The Hub-side captured value is a private claim artifact: it is absent from Task reads, Task lists, the Global Snapshot, Worker inventory, and SSE payloads.

## Non-goals

There is no Workspace-to-Worker binding, affinity, or per-Workspace Worker pool; no filesystem, worktree, directory, lock, VM, container, or sandbox management; and no Harness Session or Harness-managed Workspace lifecycle management.
