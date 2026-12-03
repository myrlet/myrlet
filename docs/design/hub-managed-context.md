# Hub-managed prompts and skills

**Accepted design from [#137](https://github.com/myrlet/myrlet/issues/137), merged in [#138](https://github.com/myrlet/myrlet/pull/138).** The normative contract now lives in [Prompt and Skill Context](../architecture/context.md); this document records the rationale and acceptance scenarios.

An operator should be able to change a Worker’s Git instructions or publish a review checklist through the Hub CLI or API. A Task submitter still supplies the goal once, on the Task. For example, “Address the comment on PR #412” is a complete goal. The submitter can leave the applicable instructions and available skills to the Hub. `preferredRole` retains its existing scheduling meaning.

## Two directories, three binding scopes

`prompts/` contains named instruction texts. `skills/` contains named directories with a `SKILL.md` entry point and any relative references, assets or scripts. For an example of a skill that spans files, see the [Myrlet skill](../../skills/myrlet/SKILL.md). The names `prompts/review` and `skills/review` can coexist and both can apply to one Task. Each directory has its own CLI commands, API resource and bindings.

The Hub owns the content and the bindings at all three scopes: Hub defaults, Workspace and Worker. Admins can edit the current contents of either directory. A binding has separate `prompts` and `skills` fields. Prompts are read in scope order (Hub, Workspace, claiming Worker) and in binding order within each scope. A repeated prompt name appears once at its most specific position. Different prompts retain their text and provenance so the reader can identify conflicting instructions. Skills form a set of options by name. A repeated skill is listed once with its binding sources. Skill listing order has no instruction precedence.

## Catalog administration on the Hub

Operators use the Hub CLI or API to read the current catalog. Admins can update a prompt, replace a skill directory or change the bindings at a scope. V1 exposes current content and gives each claim its own immutable snapshot. The proposal does not introduce a revision catalog, history browser or retention policy for shared versions.

| Operation | CLI | Hub API |
| --- | --- | --- |
| Publish a prompt or skill | `myrlet prompts put review --file review.md` or `myrlet skills put review ./review` | `PUT /v1/prompts/review` or `PUT /v1/skills/review` |
| Read the current prompt or skill entry | `myrlet prompts read review` or `myrlet skills read review` | `GET /v1/prompts/review` or `GET /v1/skills/review` |
| Set a scope’s bindings | `myrlet bindings set workspace:release-1 --prompt review --skill review` | `PUT /v1/bindings/{scope}` with separate prompt and skill lists |

## Capture and deliver the complete snapshot

In the [first claim transaction](../architecture/hub-api.md#claiming-a-task), the Hub resolves the three binding scopes and saves the ordered prompt texts, binding sources, skill index and **all bound files**, including references the Harness may open later. Editing or deleting catalog content changes what a future first claim receives. The Hub uses the bytes captured for the existing claim on every replay to its claiming Worker. An internal digest may verify transfer integrity.

The fixed budget is **1 MiB per snapshot**, measured over the entire serialized snapshot including metadata, paths, encoding overhead and file contents. The Hub checks the budget before committing the claim. An oversized snapshot leaves the Task unclaimed and returns the measured size and limit so an Admin can reduce the bindings. The limit is fixed for small instruction packages.

The Worker stages the bytes under its private Task directory and makes the snapshot available atomically after a complete, validated write. Only then may it submit the Task to the Harness. An interrupted handoff uses the existing claim-replay path to recover the same bytes. Once stored, the snapshot survives Worker restart and follows [Task-directory retention](../architecture/storage.md#worker-task-directory-retention). The existing once-only submission and recovery rules still apply. The snapshot contains no credentials. Published skill files must be regular files with safe relative paths; absolute paths, traversal and symlinks are rejected.

## Reading within an agent’s context budget

The Harness uses the [Worker-local CLI](../architecture/platform.md#execution-local-cli-commands) throughout execution. Each command reads the registered Task’s local snapshot, including when the Hub is unreachable.

| Proposed command | What the Harness receives |
| --- | --- |
| `myrlet context show <task-id>` | A bounded index of effective prompts (name, source, UTF-8 byte length) and available skills (name, sources, short description). |
| `myrlet context prompts read <task-id> [name]` | The effective prompt texts in order, or one named prompt. The startup instructions tell the Harness to read the applicable prompts before acting. |
| `myrlet context skills read <task-id> <name> [path]` | The selected skill’s `SKILL.md` by default, or a requested relative file from the same directory. The Harness chooses which skills to consult. |

Index and content reads fit within the existing local reply budget, including the serialized reply envelope. For a partial page, the CLI prints the continuation command with `--cursor` and JSON returns `nextCursor` and `done: false`. The final page returns `nextCursor: null` and `done: true`. Text pages end on UTF-8 boundaries. Reading a script returns its contents; any execution remains a separate Harness action under its existing permissions.

## Adoption and acceptance

The former Workspace prompt field and `worker.yaml` prompt field are removed so there is one authoritative source. An operator adopting this contract publishes those texts and binds them at their original scopes. The Hub then owns all reusable prompt content. Machine-local settings such as the Hub connection, Slots and Executors remain in `worker.yaml`. Each Task retains its own goal.

- Bind both resources named `review`. The prompt appears once in the ordered texts and the skill is separately discoverable by description.
- Disconnect the Hub after handoff. Finish reading a paged prompt and open a previously unread `references/checklist.md`. Both return the original content from local storage, even after a Worker restart.
- Edit a bound skill between submission and claim, then edit it again after claim. The first edit appears in this Task’s snapshot. The second appears only in subsequent first claims. Claim replay reproduces the original snapshot byte for byte.
- Try snapshots exactly at and one byte over the proposed limit. Only the former can be claimed. Interrupt a valid transfer before its final write: the Harness starts only after the complete snapshot is recovered, with at most one submission.
