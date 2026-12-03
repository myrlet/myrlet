# Hub-managed prompts and skills

**Proposed in [#137](https://github.com/myrlet/myrlet/issues/137). Pending maintainer approval.** All commands and routes below describe the proposal.

An operator should be able to change a Worker’s Git instructions or publish a review checklist through the Hub CLI or API. A Task submitter still supplies the goal once, on the Task. For example, “Address the comment on PR #412” is a complete goal. The submitter can leave the applicable instructions and available skills to the Hub. `preferredRole` retains its existing scheduling meaning.

## Two directories, three binding scopes

`prompts/` contains named instruction texts. `skills/` contains named directories with a `SKILL.md` entry point and any relative references, assets or scripts. For an example of a skill that spans files, see the [Myrlet skill](../../skills/myrlet/SKILL.md). The names `prompts/review` and `skills/review` can coexist and both can apply to one Task. Each directory has its own CLI commands, API resource and bindings.

The Hub owns the content and the bindings at all three scopes: Hub defaults, Workspace and Worker. Admins can publish a new immutable revision in either directory. A binding has separate `prompts` and `skills` fields. Prompts are read in scope order (Hub, Workspace, claiming Worker) and in binding order within each scope. A repeated prompt name appears once at its most specific position. Different prompts retain their text and provenance so the reader can identify conflicting instructions. Skills form a set of options by name. A repeated skill is listed once with its binding sources. Skill listing order has no instruction precedence.

## Current catalog and claimed context

Catalog reads return the current published revision. The [first committed claim](../architecture/hub-api.md#claiming-a-task) pins the applicable resource names, revisions and binding sources in the same transaction. An edit before claim affects a queued Task. An edit after claim leaves every page of that Task’s context on the pinned revisions, including after Worker restart or claim replay. Referenced revisions remain readable for the lifetime of the claim record.

Both kinds of reads go directly to the Hub API using the caller’s existing credential. Admins manage the catalog and bindings and can inspect a Task’s pinned context remotely. A claiming Worker can fetch its Task’s index, prompt texts and bound skill files. The Hub checks the caller’s authority and the Task’s pinned resources on every read, including continuation requests. Knowing a Task ID, path or cursor grants no additional access. A Worker cache is optional. This would change the current [Worker-local context read](../architecture/platform.md#execution-local-cli-commands).

| Operation | Proposed CLI | Proposed Hub API |
| --- | --- | --- |
| Publish a prompt or skill | `myrlet prompts put review --file review.md` or `myrlet skills put review ./review` | `PUT /v1/prompts/review` or `PUT /v1/skills/review` |
| Read the current prompt or skill entry | `myrlet prompts read review` or `myrlet skills read review` | `GET /v1/prompts/review` or `GET /v1/skills/review` |
| Set a scope’s bindings | `myrlet bindings set workspace:release-1 --prompt review --skill review` | `PUT /v1/bindings/{scope}` with separate prompt and skill lists |
| Discover claimed context | `myrlet context show <task-id>` | `GET /v1/tasks/{id}/context` |
| Read all effective prompts, or one by name | `myrlet context prompts read <task-id> [name]` | `GET /v1/tasks/{id}/context/prompts` or `…/prompts/{name}` |
| Read a skill entry or a relative file | `myrlet context skills read <task-id> <name> [path]` | `GET /v1/tasks/{id}/context/skills/{name}` with optional `path` |

## Reading within an agent’s context budget

`context show` returns a bounded index. Each prompt entry includes its name, source, revision and UTF-8 byte length. Each skill entry includes its name, sources, revision and short description. The startup instructions direct the agent to read the effective prompts before acting. One `context prompts read` request returns them in order, preserving boundaries and identifying each text. The agent chooses skills by description. A skill read defaults to `SKILL.md`; references are fetched individually when needed.

The index and content reads have bounded pages. If another page exists, the CLI prints the exact continuation command with `--cursor`; JSON returns `nextCursor` and `done: false`. The final page returns `nextCursor: null` and `done: true`. Text pages end on UTF-8 boundaries and resume without gaps or repeated content. A failed read identifies the requested revision. Fetching a skill file proves only that it was requested. Any script execution remains a Harness action under its existing permissions. File reads accept only regular files in the pinned directory and reject absolute paths, traversal and symlinks. Catalog entries must exclude credentials.

## Adoption and acceptance

Today the Workspace prompt lives on the Hub and the Worker prompt in `worker.yaml`. An operator adopting the proposed contract publishes those texts and binds them at their original scopes. The catalog then becomes the single source for both. Task prompts stay on their Tasks. Adoption of these contract changes requires maintainer approval.

- Bind both resources named `review`, claim a Task and read the complete prompt collection. The prompt appears once and the skill remains separately discoverable. Reading the skill opens `SKILL.md`.
- Publish revision 4 while a reader is between pages of revision 3. Concatenating the pages reproduces revision 3 exactly; a subsequent new claim sees revision 4.
- Read `references/checklist.md` from the claiming Worker and from an authorized operator CLI. Both receive the same pinned bytes. An unrelated worker-tier credential, an unbound skill and a path outside the skill directory are rejected.
