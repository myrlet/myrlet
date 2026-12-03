# Hub-managed prompts and skills

**Status: proposed / pending maintainer approval.** Refs [#137](https://github.com/myrlet/myrlet/issues/137).

Operators repeat delivery and review instructions in Task prompts. Workspace prompts already live on the Hub, but a Worker prompt changes only through `worker.yaml` on its machine, and a reusable procedure such as [`skills/myrlet`](../../skills/myrlet/SKILL.md) spans `SKILL.md` plus relative references. Hub ownership of that text and those directories lets one edit reach every affected claim and shows an operator what a claim received.

## Ownership and layering

The catalog holds **prompts** (one named immutable text revision) and **skills** (one named immutable directory revision holding a required `SKILL.md` plus relative references, assets, and optional scripts as one tree). Content never changes in place; an edit publishes a new revision.

Bindings are ordered name lists at three scopes: Hub defaults, a Workspace, then the claiming Worker. Resolution concatenates them in that order, preserving each list's order; that order is the precedence, and no binding rewrites another's text.

- **Provenance** — each entry records its scope (`hub`, `workspace:<id>`, `worker:<id>`), name, revision, and kind.
- **Duplicates** — a resource bound at several scopes appears once at its most specific position, so a Worker can reposition a default without copying text; identical text under different names is not merged.
- **Conflicts** — contradictory instructions are not reconciled: both appear in order, the later one reading as narrower.

The Task goal stays on the Task and is delivered verbatim. There is no per-Task template selection, required-skill list, or role abstraction; `preferredRole` remains a soft scheduling hint and never selects content.

## Claim pinning

The [first committed claim](../architecture/hub-api.md#claiming-a-task) extends here: the claim transaction resolves ordered bindings and pins each entry, skill revisions included, to a concrete revision. The claim response and the Worker's `task.json` carry it, like today's captured prompts in [Storage](../architecture/storage.md#worker-per-task-directory-and-taskjson). Replay returns the same pin, and later edits cannot change a claimed Task's context. Pinned revisions stay readable while any claim references them.

An edit therefore differs by Task state:

- **`held` / `queued`** (unclaimed) — no pin exists; the next claim resolves current bindings and revisions.
- **`dispatched`** (running) — the pin is frozen; the edit affects only future claims.

## Operator flow (proposed, not shipped)

Catalog writes are Admin-only Hub routes; claimed-task reads stay Worker-local with no Hub credential, as in [Platform](../architecture/platform.md#execution-local-cli-commands).

| Operation | Proposed CLI / API |
| --- | --- |
| Publish a revision | `myrlet prompts put <name> --file p.md`, `myrlet skills put <name> <dir>` / `PUT /v1/prompts/{name}`, `PUT /v1/skills/{name}` |
| Bind ordered names | `myrlet bindings set worker:wkr_… --order review-followup` / `PUT /v1/bindings/{scope}` |
| Read pinned context or a file | `myrlet context show <task-id>`, `myrlet context read <task-id> <skill> <path>` / none, Worker socket |

`context show` returns ordered entries with provenance plus pinned skill metadata (name, revision, `SKILL.md` description, file list) and no skill bytes; `context read` returns one pinned file on demand. On a cache miss the Worker may fetch only a file from a skill revision pinned to a Task it claimed. A failed fetch reports the requested revision and path and never falls back to the latest revision.

## Available, read, executed

- **Made available** — pinned to the claim, with metadata in the local context; files are not fetched.
- **Requested/read** — the Harness asked for a file through `context read`; the Worker keeps a local receipt; the Hub records no read fact.
- **Executed** — at most what the Harness's own stdout shows in [Activity](../architecture/harness-integration.md#activity-capture). Myrlet never asserts a skill was followed and adds no monitoring subsystem.

The Worker serves regular files under the pinned skill directory and rejects absolute paths, traversal and symlinks under the existing [path-safety rules](../architecture/security.md). A script can be read like any other file. Reading it never starts a process. Any later execution belongs to the Harness and uses its existing permissions. Catalog content must exclude credentials. Publishing a skill leaves global Harness configuration under operator control.

## Adopting today's prompts

Pre-release, adoption is explicit and one-way. `workspace.prompt` and the `worker.yaml` `prompt` would leave the contract in the same Architecture Change that introduces the catalog. One step publishes each value as a revision bound at the matching scope; afterwards the catalog is the only source of truth. A dual-read path or "catalog if present, YAML otherwise" rule would leave two authoritative sources; neither is acceptable.

## Example: a review follow-up

An operator publishes `review-followup` and the `pr-review-followup` skill, whose `SKILL.md` points at `references/checklist.md`, binds both at Hub defaults, and adds a Workspace binding placing `review-followup` last for `release-1`. A Task is submitted with only its goal: "Address the review comment on PR #412 and reply on the thread." At claim the Hub resolves two entries in order: the Hub-bound skill at revision 3 and the Workspace-bound prompt. The Worker shows both entries and their sources in `context show`.

While it runs, the operator fixes a typo in `references/checklist.md` and republishes the skill as revision 4. The Task still reads revision 3, a retried Task claims revision 4, and replaying the first claim after a restart returns revision 3.

## Acceptance scenario

- `context show` lists ordered entries with scope, name, revision, and pinned skill metadata, with no skill bytes.
- `context read <task-id> pr-review-followup references/checklist.md` returns exactly the pinned bytes; `../secrets`, an absolute path, and a symlink are rejected.
- A Task queued at edit time claims the new binding; one dispatched before keeps its pin across replay and restart.
- No Task or Hub record gains a "prompt read" or "skill used" field.
