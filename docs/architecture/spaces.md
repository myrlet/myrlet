# Spaces

A **Space** is a persistent, logical grouping of Tasks and their shared instructions, with a stable identifier and a display name. Spaces can represent development, operations, creative work, marketing, research, or any other activity. A Space is a Hub authorization boundary for Worker discovery, Task reads, execution admission, and live cross-Task collaboration. It is not a filesystem workspace, Git worktree, Harness Session or Workspace, sandbox, security isolation, or Worker affinity.

Tasks reference exactly one Space through `spaceId`. The default Space is `general`, which always exists and cannot be deleted. `tags` remain a separate, independent Task field.

## Model

| Field | Meaning |
| --- | --- |
| `id` | Stable identifier. ASCII token of 1–64 characters: ASCII alphanumerics and `.`, `_`, `:`, `+`, `-`. The exact values `.` and `..` are rejected because they cannot round-trip as one URL path segment. Immutable. |
| `name` | Operator-facing display name, nonblank, at most 128 characters. Not unique. |
| `createdAtMs` / `updatedAtMs` | Hub-owned timestamps. |

A Space has at most one optional [Space Prompt](context.md#scoped-prompts) with the deterministic ID `space:<id>`. The Prompt is not a Space field; it is managed through the Prompt routes and removed together with its Space.

## Worker Space grants

Each Space has a persistent per-Worker access grant with ordered levels:

| Level | Authority in the Space |
| --- | --- |
| `read` | Discover Tasks and read their full records, including Rounds, Activity, Result, and Artifacts and the raw archive. |
| `collaborate` | `read`, plus claim and run `queued` Tasks in the Space and live Append/Interrupt/Close control of another live Task in the same Space through the existing live control route. Close stays graceful and never finishes the Task. |

- `general` grants `collaborate` to every approved, unrevoked Worker; no explicit row is needed and its grant cannot be overridden or revoked through the API.
- Every other Space is restricted by default. An Admin writes one explicit grant row keyed by `(spaceId, workerId)` with one of the two levels. Raising or lowering the level replaces the row; revoking deletes it.
- Access is evaluated server-side from current stored Worker trust and grant state. A revoked Worker has no access. A pending Worker has no implicit `general` access but may hold an explicit grant; the ordinary approval gate still prevents it from claiming.
- A grant is a Hub authorization fact, not Worker affinity, a routing preference, or a claim about external VM/container/OS isolation. It does not change Task ownership, Task-management authority, or Owner/Admin global privileges.
- A dependency, parent/child relationship, related-Task summary, or Task ID never grants Space access. Worker-scoped reads and live control check the target Task's own Space grant.
- A Worker keeps access to its own already-claimed Task for reading and execution reporting after a grant is revoked. Revocation never releases a claim or blocks the claim's ordered lifecycle; claim replay for an existing claim remains recoverable. New claims in that Space are refused.
- A grant change emits the existing `space.changed { id, removed: false }` invalidation so Space catalogs refresh. Deleting a Space deletes its grant rows in the same transaction.

## Task reference

- `TaskDefinition.spaceId` names an existing Space; an absent field defaults to `general`.
- Task create, pending edit, and Bundle import reject an unknown `spaceId` with `400 InvalidInput`. The reference is checked inside the same SQLite write that stores the Task.
- A Space referenced by any Task, terminal or not, is **in use** and cannot be deleted.
- Task list accepts a `spaceId` exact-match filter. Snapshot, Task Bundle, and Task reads expose the Task's `spaceId`.
- Changing a Task's Space affects only that Task. It does not move the Task Tree, rewrite children, or alter dependencies. A Task with any dependency edge (as prerequisite or dependent) cannot change Space until its edges are removed. A later first claim captures the new Space's Prompt.
- Declared sibling dependencies must reference Tasks in the same Space; create, pending edit, and Bundle import reject a cross-Space dependency with `400 InvalidInput`.

## Authorization and routes

The Space catalog is Hub data, not Worker inventory. A Worker credential sees only the Spaces it may read; a Task outside that boundary is concealed as `404 NotFound`.

| Method & Path | Authorization | Purpose |
| --- | --- | --- |
| `GET /v1/spaces` | Global readers; Worker | Global readers receive `{ spaces: [Space] }`, id-ordered. A Worker receives only Spaces where it holds `read` or higher (`general` for an approved Worker). |
| `GET /v1/spaces/{id}` | Global readers; Worker with `read` | One `Space` object. A Worker without `read` receives `404 NotFound`. |
| `POST /v1/spaces` | Admin only | Create `{ id, name }`; duplicate id is `409 SpaceExists`. |
| `PATCH /v1/spaces/{id}` | Admin only | Update a present `name`. |
| `DELETE /v1/spaces/{id}` | Admin only | Delete an unreferenced Space and its grants and Space Prompt. `general` returns `409 SpaceProtected`; a referenced Space returns `409 SpaceInUse`. |
| `GET /v1/spaces/{id}/grants` | Global readers | Explicit grants for the Space, Worker-ID ordered, as `{ spaceId, grants: [{ spaceId, workerId, level, createdAtMs, updatedAtMs }] }`. `general` has no explicit grants. |
| `PUT /v1/spaces/{id}/grants/{workerId}` | Admin only | Create or change one explicit grant with `{ level: "read" \| "collaborate" }`. The same level is an idempotent read; an unknown or revoked Worker is `404 NotFound`; a `general` grant is `400 InvalidInput`; changing a level emits `space.changed`. |
| `DELETE /v1/spaces/{id}/grants/{workerId}` | Admin only | Revoke one explicit grant and return `{ spaceId, workerId, removed: true }`. An absent grant is `404`; `general` is `400 InvalidInput`. |

Every catalog change appends one `space.changed { id, removed }` event; unused Space Prompt rows are removed with the Space. Request validation is enforced at the storage interface, so no direct store caller can bypass the id, name, or grant rules.

## Non-goals

There is no Space-to-Worker binding, affinity, or per-Space Worker pool; no filesystem, worktree, directory, lock, VM, container, or sandbox management; and no Harness Session or Harness-managed Workspace lifecycle management. Space grants add no collaboration service, Inbox, workflow engine, or new Task state.
