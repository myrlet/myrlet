# Prompt and Skill Context

Myrlet owns reusable instructions and complete skill directories at three binding scopes. A Task still carries its own goal in `TaskDefinition.prompt`; the Hub-managed context supplies reusable delivery and review guidance. Routing roles and authorization remain independent of prompt text, skill contents, and catalog administration.

## Two catalogs and three binding scopes

`prompts/` contains named instruction texts. `skills/` contains named directories with a `SKILL.md` entry point and any relative references, assets, or scripts. The names `prompts/review` and `skills/review` are separate resources and can coexist.

A prompt or skill name is one safe ASCII token of 1–64 characters: ASCII alphanumerics and `.`, `_`, `:`, `+`, `-`; the exact values `.` and `..` are rejected because they cannot round-trip as one URL path segment. Skill file paths are relative, non-empty, use `/` separators, contain no `.` or `..` component, and never name an absolute path. Published skill files are regular UTF-8 files; symlinks are rejected at collection time.

The Hub owns catalog content and bindings at exactly three scopes:

| Scope token | Applies to |
| --- | --- |
| `hub` | Every Task claim. |
| `workspace:<workspaceId>` | Claims for Tasks in that existing Workspace. |
| `worker:<workerId>` | Claims made by that existing Worker. |

Each binding has separate ordered `prompts` and `skills` name lists. A binding write replaces both lists at that scope. Updates replace the current catalog content in place. V1 exposes current content only: there is no revision catalog, history browser, retention policy, or user-facing revision identifier.

## Resolution and duplicate handling

On the first committed claim the Hub resolves the three scopes in order: Hub, the Task's Workspace, then the claiming Worker. Within a scope, prompt names keep binding order.

- A repeated prompt name appears once at its most specific position: a Worker binding suppresses the Workspace and Hub occurrences, and a Workspace binding suppresses the Hub occurrence. Different prompt names retain their own text and source.
- Skills form a set by name. A repeated skill is listed once and records every scope that bound it, in Hub → Workspace → Worker order. Skill listing order has no instruction precedence.

Each resolved prompt carries its name, the canonical binding scope that supplied it, and the full text. Each resolved skill carries its name, all binding sources, a short description derived from `SKILL.md` (or supplied explicitly), and every file with its full text.

## Claim snapshot and budget

The **first committed claim** resolves the context and stores the complete snapshot on the Task row in the same single-writer transaction as the claim. The snapshot includes ordered prompt texts, sources, skill metadata, paths, and all bound file contents, including references the Harness may open later. Editing or replacing catalog content changes what a future first claim receives; it never changes an existing claim.

A replayed claim for the same Task, Worker, and Slot returns the stored snapshot byte for byte. The captured snapshot is a private claim artifact: it is absent from Task reads, Task lists, the Global Snapshot, Worker inventory, and SSE payloads.

The serialized snapshot is measured with `serde_json` over the complete object, including metadata, paths, JSON encoding overhead, and file contents. The fixed budget is **1 MiB per snapshot** ([Configuration — Fixed Constants](configuration.md#fixed-constants)). The Hub checks the budget before writing any claim field. An oversized snapshot leaves the Task `queued` and unclaimed and returns `409 ContextSnapshotTooLarge` with the measured size and limit in the message, so an Admin can reduce the bindings.

The Worker stages the snapshot under its private Task directory and makes it available atomically only after a complete, validated write. It submits the Task to the Harness only after that durable registration. An interrupted handoff recovers the same snapshot through claim replay, and the existing at-most-once submission rule still applies. The snapshot contains no credentials.

## Catalog API and CLI

Reads require an Owner or Admin global reader; every write requires Admin.

| Operation | CLI | Hub API |
| --- | --- | --- |
| List current prompts | `myrlet prompts list` | `GET /v1/prompts` |
| Read a prompt | `myrlet prompts read review` | `GET /v1/prompts/review` |
| Publish/replace a prompt | `myrlet prompts put review --file review.md` | `PUT /v1/prompts/review` with `{ "text": "…" }` |
| List current skills | `myrlet skills list` | `GET /v1/skills` |
| Read a skill directory | `myrlet skills read review` | `GET /v1/skills/review` |
| Publish/replace a skill | `myrlet skills put review ./review` | `PUT /v1/skills/review` with `{ "files": [{ "path": "SKILL.md", "text": "…" }] }` |
| Read a scope binding | `myrlet bindings show workspace:release-1` | `GET /v1/bindings/workspace:release-1` |
| Replace both binding lists | `myrlet bindings set workspace:release-1 --prompt review --skill review` | `PUT /v1/bindings/workspace:release-1` with `{ "prompts": ["review"], "skills": ["review"] }` |

The skill write replaces the whole directory atomically and must include `SKILL.md`. Binding writes reject an unknown scope, an unknown prompt or skill, and duplicate names inside one list. The Workspace and Worker scope references must already exist. Prompt lists return only metadata (`name`, UTF-8 `byteLength`, timestamps); reading a named prompt returns its full text.

## Local reads and paging

The Harness uses only the [execution-local CLI](platform.md#execution-local-cli-commands) for context reads. Each command reads the registered Task's local snapshot and never contacts the Hub, so it works while the Hub is unreachable and after a Worker restart.

| Command | Result |
| --- | --- |
| `myrlet context show <task-id>` | Bounded index: effective prompts (`name`, `source`, UTF-8 byte length) and skills (`name`, `sources`, short description). |
| `myrlet context prompts read <task-id> [name]` | Effective prompt texts in order, or one named prompt. |
| `myrlet context skills read <task-id> <name> [path]` | The selected skill's `SKILL.md` by default, or one relative file from the same snapshot. |

Index and content reads fit the complete serialized local reply budget, including envelope fields and JSON escaping. The index reports `truncated` when either the fixed entry bound or the reply-size budget clips it; it is never silently presented as complete. Content reads are explicitly paged: a partial page returns `nextCursor` and `done: false`; the final page returns `nextCursor: null` and `done: true`. Page text ends on UTF-8 boundaries and is further reduced when JSON escaping would exceed the reply limit, so concatenating pages reconstructs the original text exactly. The CLI prints the concrete, shell-safe continuation command with `--cursor`, using the plural `context skills read` form and preserving the exact relative skill path. Reading a script returns its contents; executing it remains a separate Harness action under the Harness's existing permissions.

## Adoption, non-goals, and security

Before this contract, a reusable prompt could live on a Workspace row or in `worker.yaml`. Those fields are removed so there is only one authoritative source. An operator adopting existing content publishes each former Workspace prompt and binds it at `workspace:<id>`, and publishes each former Worker prompt and binds it at `worker:<id>`. The Task goal remains on the Task. Machine-local settings such as the Hub connection, Slots, and Executors remain in `worker.yaml`.

Catalog administration is not a revision-management feature. The snapshot introduces no automatic script execution, new permission, new Task state, or live Hub dependency for Harness reads. The Harness chooses which skills to consult. Prompt and skill bodies must not contain secrets or credentials because the Harness can read them locally for a claimed Task. Existing authorization, safe-path, and symlink-rejection rules still apply.
