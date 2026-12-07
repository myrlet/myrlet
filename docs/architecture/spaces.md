# Spaces

A **Space** is a persistent, logical grouping of Tasks and their shared instructions, with a stable identifier and a display name. Spaces can represent development, operations, creative work, marketing, research, or any other activity. A Space is not a filesystem workspace, Git worktree, Harness Session or Workspace, sandbox, security boundary, or Worker affinity.

Tasks reference exactly one Space through `spaceId`. The default Space is `general`, which always exists and cannot be deleted. `tags` remain a separate, independent Task field.

## Model

| Field | Meaning |
| --- | --- |
| `id` | Stable identifier. ASCII token of 1–64 characters: ASCII alphanumerics and `.`, `_`, `:`, `+`, `-`. The exact values `.` and `..` are rejected because they cannot round-trip as one URL path segment. Immutable. |
| `name` | Operator-facing display name, nonblank, at most 128 characters. Not unique. |
| `createdAtMs` / `updatedAtMs` | Hub-owned timestamps. |

A Space has at most one optional [Space Prompt](context.md#scoped-prompts) with the deterministic ID `space:<id>`. The Prompt is not a Space field; it is managed through the Prompt routes and removed together with its Space.

## Task reference

- `TaskDefinition.spaceId` names an existing Space; an absent field defaults to `general`.
- Task create, pending edit, and Bundle import reject an unknown `spaceId` with `400 InvalidInput`. The reference is checked inside the same SQLite write that stores the Task.
- A Space referenced by any Task, terminal or not, is **in use** and cannot be deleted.
- Task list accepts a `spaceId` exact-match filter. Snapshot, Task Bundle, and Task reads expose the Task's `spaceId`.
- Changing a Task's Space affects only that Task. It does not move the Task Tree, rewrite children, or alter dependencies. A later first claim captures the new Space's Prompt.

## Authorization and routes

The Space catalog is Hub data, not Worker inventory.

| Method & Path | Authorization | Purpose |
| --- | --- | --- |
| `GET /v1/spaces` | Owner/Admin global reader | Whole catalog, id-ordered. |
| `GET /v1/spaces/{id}` | Owner/Admin global reader | One catalog entry. |
| `POST /v1/spaces` | Admin only | Create `{ id, name }`; duplicate id is `409 SpaceExists`. |
| `PATCH /v1/spaces/{id}` | Admin only | Update a present `name`. |
| `DELETE /v1/spaces/{id}` | Admin only | Delete an unreferenced Space. `general` returns `409 SpaceProtected`; a referenced Space returns `409 SpaceInUse`. |

Every change appends one `space.changed { id, removed }` event. Request validation is enforced at the storage interface, so no direct store caller can bypass the id or name rules. Deleting a Space deletes its Space Prompt in the same transaction.

## Non-goals

There is no Space-to-Worker binding, affinity, or per-Space Worker pool; no filesystem, worktree, directory, lock, VM, container, or sandbox management; and no Harness Session or Harness-managed Workspace lifecycle management.
