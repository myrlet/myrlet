# Workspaces

A **Workspace** is a persistent, logical grouping of Tasks with a stable identifier and a display name. It is not a filesystem workspace, Git worktree, Harness Session, sandbox, security boundary, Worker affinity, or a second prompt catalog.

Tasks reference exactly one Workspace through `workspaceId`. The default Workspace is `general`, which always exists and cannot be deleted. `tags` remain a separate, independent Task field.

## Model

| Field | Meaning |
| --- | --- |
| `id` | Stable identifier. ASCII token of 1–64 characters: ASCII alphanumerics and `.`, `_`, `:`, `+`, `-`. The exact values `.` and `..` are rejected because they cannot round-trip as one URL path segment. Immutable. |
| `name` | Operator-facing display name, nonblank, at most 128 characters. Not unique. |
| `createdAtMs` / `updatedAtMs` | Hub-owned timestamps. |

Reusable instruction text is not a Workspace field. It belongs to the Hub-managed [prompt and skill context](context.md) and is bound to a Workspace scope with `workspace:<id>`. There is exactly one authoritative prompt source.

## Task reference

- `TaskDefinition.workspaceId` names an existing Workspace; an absent field defaults to `general`.
- Task create, pending edit, and Bundle import reject an unknown `workspaceId` with `400 InvalidInput`. The reference is checked inside the same SQLite write that stores the Task.
- A Workspace referenced by any Task, terminal or not, is **in use** and cannot be deleted.
- Task list accepts a `workspaceId` exact-match filter. Snapshot, Task Bundle, and Task reads expose the Task's `workspaceId`.
- Changing a Task's Workspace affects only that Task. It does not move the Task Tree, rewrite children, or alter dependencies. A later first claim uses the new Workspace's binding scope.

## Authorization and routes

The Workspace catalog is Hub data, not Worker inventory.

| Method & Path | Authorization | Purpose |
| --- | --- | --- |
| `GET /v1/workspaces` | Owner/Admin global reader | Whole catalog, id-ordered. |
| `GET /v1/workspaces/{id}` | Owner/Admin global reader | One catalog entry. |
| `POST /v1/workspaces` | Admin only | Create `{ id, name }`; duplicate id is `409 WorkspaceExists`. |
| `PATCH /v1/workspaces/{id}` | Admin only | Update a present `name`. |
| `DELETE /v1/workspaces/{id}` | Admin only | Delete an unreferenced Workspace. `general` returns `409 WorkspaceProtected`; a referenced Workspace returns `409 WorkspaceInUse`. |

Every change appends one `workspace.changed { id, removed }` event. Request validation is enforced at the storage interface, so no direct store caller can bypass the id or name rules. Deleting a Workspace also removes its empty `workspace:<id>` binding row; Tasks that referenced it prevent deletion.

## Non-goals

There is no Workspace prompt field, Workspace-to-Worker binding, affinity, or per-Workspace Worker pool; no filesystem, worktree, directory, lock, VM, container, or sandbox management; and no Harness Session or Harness-managed Workspace lifecycle management.
