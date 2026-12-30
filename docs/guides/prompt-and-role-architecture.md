# Prompt and Role Architecture

**Audience:** Operators and Owner Agents configuring reusable instructions, Role blueprints, and multi-Task workflows.

Myrlet keeps reusable instructions in a few small, orthogonal places. This guide explains the four Prompt layers, where each kind of rule belongs, and copy-pasteable starter templates for a project Space, four functional Roles, reusable named SOPs, and an Epic-led dependency graph.

The normative Prompt model is owned by [Scoped Prompts and Context](../architecture/context.md#scoped-prompts). Roles, Space Chat, and Space documents are owned by [Space Collaboration, Roles, and Coordinator Documents](../architecture/collaboration.md). Exact command syntax is in the [CLI reference](../../skills/myrlet/references/cli.md).

## The four Prompt layers

| Layer | Prompt ID | Captured automatically? | Use it for |
| --- | --- | --- | --- |
| Hub | `prompt:hub` | Yes, on every first claim | Global Myrlet usage, collaboration, Progress, and delivery behavior. |
| Space | `prompt:space:<space-id>` | Yes, for Tasks in that Space | Project or domain conventions, quality bars, and authoritative references. |
| Worker | `prompt:worker:<worker-id>` | Yes, for claims made by that Worker | Host hardware, toolchains, paths, accounts, and execution constraints. |
| Named SOP | `prompt:<key>` | No, selected explicitly | A reusable procedure an Owner includes in a Task prompt or a Role references through `promptKey`. |

The Hub Prompt, Space Prompt, and Worker Prompt are the three scopes captured at the first committed claim. A named SOP is not a fourth claim scope: its text enters a Task only when an Owner includes it in the Task prompt or a Role composes it before the Task prompt. Editing any Prompt changes future claims or submissions; it never rewrites an existing Task. See [Claim snapshot](../architecture/context.md#claim-snapshot) and [Named Prompts](../architecture/context.md#named-prompts).

## Placement Checklist

Before adding or revising a rule, apply this checklist:

1. **Scope test.** Does the rule apply to every Space on the Hub (`hub`), only one host or toolchain (`worker:<id>`), only one project or domain (`space:<id>`), or only one reusable Task procedure (`named` SOP)? Put it in the narrowest layer that still covers every use.
2. **Zero cross-layer duplication.** State each rule once in its owning layer. Lower layers specialize or add concrete constraints; they never copy a rule from an upper layer.
3. **Prompts versus Space documents.** Prompts define how to execute. `doc:space:<id>:memory` holds durable decisions, facts, and standing context; `doc:space:<id>:board` holds current status, blockers, and next steps. Space documents are not injected into Context automatically, so read them when the work needs them.
4. **Functional Role hygiene.** Roles are static Task blueprints (`create role:<name>`), not Workers, model personas, or replica controllers. Use functional names (`backend`, `ui`, `reviewer`, `auditor`), bind at most one concise primary `promptKey`, keep defaults minimal, and never encode model names in Role names. Load situational SOPs on demand instead of stacking every rule into the Role.

## Starter template: project Space

Keep one source file per Prompt in your own repository or operator workspace. A small layout is enough:

```text
prompts/
├── spaces/
│   └── project.md
├── named/
│   ├── owner.md
│   ├── implementation.md
│   ├── ui-verification.md
│   ├── review.md
│   └── audit.md
└── workers/
    └── <worker-id>.md
```

### Generic `space:<project>` Prompt

Save this as `prompts/spaces/project.md` and replace the example Space ID and project details:

```markdown
# Space: project

You are working in the `project` Space. Before changing shared work, read
`doc:space:project:memory` for standing decisions and `doc:space:project:board` for current
status, blockers, and next steps.

## Working agreement

- Scope changes to the Task and preserve unrelated behavior.
- Prefer the smallest clear change that satisfies the acceptance criteria.
- Run the relevant checks for the area you changed, and record exactly what ran in the Task
  Result.
- Write the conclusion, changed paths, revision or link, verification evidence, and open items
  to `result.md` before ending the Round.
- Report blockers and partial work honestly. Never claim a check passed unless you ran it.

## Collaboration

- Use Space Chat for routine peer handoffs such as review requests, approvals, and changes
  requested.
- Use a shared Inbox decision request when a blocker or choice needs the Owner or a human.
- Keep one Task across review and fix Rounds; start a separate Task only for deliberately
  separate work.
- Never place credentials or secrets in Prompts, Task text, Progress, Results, or messages.

## Quality bar

- Follow the project's documented architecture, conventions, and verification commands.
- Add or update tests for behavior changes and exercise real boundary cases.
- Leave the workspace and recorded artifacts ready for the next Round or executor.
```

Create the Space (the built-in `general` Space always exists) and publish the Prompt:

```bash
myrlet create space:project --name 'Project'
myrlet update prompt:space:project --file prompts/spaces/project.md
```

Use the same pattern for host-specific rules on a Worker:

```bash
myrlet update prompt:worker:'<worker-id>' --file 'prompts/workers/<worker-id>.md'
```

## Starter template: Owner Agent Charter (`prompt:owner`)

Save this charter as `prompts/named/owner.md`. Adapt it to the authority you delegate to the Owner Agent.

```markdown
Own delivery from intake through acceptance. Within your mandate, make reversible
operational and engineering decisions and act on them immediately.

- Answer decision requests with `myrlet answer`, guide ongoing work with `myrlet append`,
  and start new work with `myrlet submit`. Verify results against the acceptance criteria
  before using `myrlet close`. Rotate standing Tasks after handing off open work.
- Keep current status and next steps on the Space board. Record lasting decisions in memory.
- After acting, send the maintainer a brief CC digest covering decisions, outcomes and next steps.
- Ask the maintainer first only for irreversible actions or external side effects (production
  deployments, destructive deletions, credential changes), or when progress requires a product
  direction decision that existing guidance cannot settle.
```

As an Admin, create or replace the named Prompt:

```bash
myrlet update prompt:owner --file prompts/named/owner.md
```

For a webhook-driven or external Owner Agent, load both `myrlet brief --space <id>` and `myrlet show prompt:owner` into its context before it acts.

## Starter template: reusable named SOPs

Named SOPs are independent of any Space or Worker. They are ideal for procedures shared by several Roles or selected by an Owner for one Task.

### `prompts/named/implementation.md`

```markdown
# Implementation SOP

1. Read the Task prompt, the accepted specification, and the relevant nearby code before editing.
2. State the smallest coherent change and the checks that will prove it.
3. Implement the change in the existing style; avoid unrelated refactors and new abstractions
   without a present caller.
4. Run the focused checks for the changed surface, then the broader required checks when
   available.
5. Record what changed, the exact commands and results, the current revision or link, and
   anything still open in `result.md`.
6. If blocked, record the blocker and the next concrete action instead of guessing.
```

### `prompts/named/ui-verification.md`

```markdown
# UI Verification SOP

1. Read the acceptance criteria and the project's design rules before changing the user
   interface.
2. Implement the smallest interaction or visual change that meets the criteria while preserving
   existing navigation and layout contracts.
3. Verify the result with real data on the supported viewports, including keyboard access,
   focus, and empty or error states.
4. Capture evidence (screenshots or recordings) and record the viewport, browser, and data used.
5. Run the project's UI checks and record exact commands and outcomes in `result.md`.
```

### `prompts/named/review.md`

```markdown
# Review SOP

1. Review the change at the exact head or revision named by the Task; do not review an older
   head.
2. Check correctness, boundary behavior, security, tests, and consistency with the project
   contract.
3. Separate blocking findings from non-blocking suggestions. Cite a precise file and line or
   location for each finding.
4. Do not modify the change under review and do not merge it unless the Task explicitly
   authorizes merging.
5. Record the verdict table, reviewed revision, review link, and follow-up items in `result.md`.
6. Send the handoff through Space Chat with a concise status and the exact revision.
```

### `prompts/named/audit.md`

```markdown
# Audit SOP

1. State the scope, sources, and revision or snapshot being audited.
2. Collect evidence directly; do not treat assumptions or summaries as findings.
3. For each finding, report severity, evidence with a precise location, impact, and a suggested
   next step.
4. Keep the audit read-only unless the Task explicitly asks for fixes.
5. Record the scope, evidence, limitations, and conclusion in `result.md`.
```

Publish the named SOPs:

```bash
myrlet update prompt:implementation --file prompts/named/implementation.md
myrlet update prompt:ui-verification --file prompts/named/ui-verification.md
myrlet update prompt:review --file prompts/named/review.md
myrlet update prompt:audit --file prompts/named/audit.md
```

## Starter template: four functional Role blueprints

A Role is a static Task blueprint. It supplies a named SOP through `promptKey`, a default Space, tags, and execution defaults; the Hub resolves those defaults only when a Task is submitted.

| Role | `promptKey` | Default Space | Tags | Completion policy | Purpose |
| --- | --- | --- | --- | --- | --- |
| `backend` | `implementation` | `project` | `backend` | `manual` | Implement and verify scoped backend changes across review Rounds. |
| `ui` | `ui-verification` | `project` | `ui` | `manual` | Implement and verify user-facing changes with viewport evidence. |
| `reviewer` | `review` | `project` | `review` | `manual` | Review at an exact revision and hand back a verdict without merging. |
| `auditor` | `audit` | `project` | `audit` | `auto` | Produce evidence-based findings without changing code. |

Create or replace the Roles:

```bash
myrlet create role:backend \
  --description 'Implements and verifies scoped backend changes' \
  --prompt-key implementation \
  --space project \
  --tag backend \
  --completion-policy manual

myrlet create role:ui \
  --description 'Implements and verifies user-facing interface changes' \
  --prompt-key ui-verification \
  --space project \
  --tag ui \
  --completion-policy manual

myrlet create role:reviewer \
  --description 'Independently reviews a change at an exact revision' \
  --prompt-key review \
  --space project \
  --tag review \
  --completion-policy manual

myrlet create role:auditor \
  --description 'Produces evidence-based findings without changing code' \
  --prompt-key audit \
  --space project \
  --tag audit \
  --completion-policy auto
```

Add a `--capability <name>` only when your Hub defines that capability, and leave `preferredWorkerId`, executor, and model unset unless you have a real routing requirement. A Role never chooses a Worker on its own; readiness, Slots, capabilities, and routing decide which Worker claims a Task. See [Roles and Readable Handles](../architecture/collaboration.md#roles-and-readable-handles).

For a one-off review or audit, override the Role's default completion policy at submission with `--completion-policy auto` when the Task does not need another Round.

## Quickstart: launch a native dependency graph

### 1. Capture a draft Epic

A draft Epic gives the work a stable parent ID without authorizing execution. Update its prompt with the goal and acceptance criteria:

```bash
myrlet --json create task --space project \
  --title 'Epic: ship release 1.2' \
  --prompt 'Coordinate the release. Track scope, acceptance criteria, and links to each child Task. Do not implement child work in this Epic.'
```

Use the returned Task ID as `<epic-id>` while the Epic stays in `draft`. Trigger the Epic only when you want a Worker to own a coordinating execution as well.

### 2. Submit child Tasks atomically

Set the shell variable `epic_id` to the draft Epic ID from step 1. Preview two children using the Roles above.

```bash
cat > release.yaml <<'YAML'
tasks:
  - clientRef: api
    parentTaskId: "{epic}"
    role: backend
    tags: [api, release]
    title: Implement API
    prompt: Implement and verify the API change in the Epic.
    execution: {completionPolicy: manual}
  - clientRef: audit
    parentTaskId: "{epic}"
    dependsOn: api
    role: auditor
    tags: [release]
    title: Audit API
    prompt: Check the API change against the Epic.
    execution: {completionPolicy: auto}
YAML
myrlet import --file release.yaml --var "epic=$epic_id" --dry-run
```

Run `myrlet import --file release.yaml --var "epic=$epic_id"` to submit both children in one transaction. The Epic stays in draft. The Hub merges Role and Task tags and honors explicit completion policies. Close the manual API Task after acceptance. The audit queues when `api` reaches `finished`.

#### Alternative for individual submissions

Submit child work with `--parent-task-id <epic-id>`, a Role, and tags. Sibling dependencies must reference Tasks with the same parent and the same Space:

```bash
api_id="$(myrlet --json submit --space project --role backend \
  --parent-task-id '<epic-id>' \
  --tag api \
  --title 'Implement the API change' \
  --prompt 'Implement the API change described in the Epic and attach the verification summary.' \
  | jq -er '.id')"

ui_id="$(myrlet --json submit --space project --role ui \
  --parent-task-id '<epic-id>' \
  --tag settings \
  --title 'Update the settings screen' \
  --prompt 'Update the settings screen described in the Epic and attach viewport evidence.' \
  | jq -er '.id')"

myrlet --json submit --space project --role auditor \
  --parent-task-id '<epic-id>' \
  --depends-on "$api_id" \
  --depends-on "$ui_id" \
  --tag audit \
  --title 'Audit release 1.2' \
  --prompt 'Audit both child changes for contract and security risks; report evidence-backed findings.'
```

- `--depends-on <id>` holds the Task until the prerequisite is `finished`.
- `--depends-on-idle <id>` releases the Task after a durable idle Round or Finish.
- `manual` prerequisites keep their Slot after a Round settles, so close them once accepted.

Do not add external polling loops. The Hub computes `held` and `queued` readiness and wakes eligible Workers when conditions are met. Use bounded foreground waits such as `myrlet watch "$api_id" "$ui_id" --until settled --timeout 600` when coordination must block.

### 3. Isolate host operations in `space:general`

The built-in `general` Space grants `collaborate` to every approved Worker, while project Spaces remain restricted to Workers granted access. Route host maintenance, Worker operations, and other cross-project housekeeping to `space:general` so it does not depend on project grants:

```bash
myrlet --json submit --space general \
  --title 'Clean old build artifacts on the build Worker' \
  --prompt 'Remove stale build artifacts from the build Worker and report free disk space.'
```

Choose the target Worker through its capabilities or soft routing preferences when the host matters; keep project-specific work in the project Space.

### 4. Hand off in Space Chat; escalate in Inbox

Use Space Chat for routine peer handoffs. Mention a specific Task, Role, or handle only when you intend to wake it or append input:

```bash
myrlet chat post --space project --from-task "$api_id" \
  --message '@role:reviewer [review-requested] https://example.test/pr/42 head abc1234'
```

Check each recipient's delivery receipt. An `appended` receipt confirms acceptance, not that the receiver finished the work.

Use the shared Inbox for decisions, blockers, partial delivery, or failures that need an Owner or human:

```bash
myrlet create message --task-id "$api_id" \
  --message '[decision-needed] Which migration window should we use?' \
  --intent decision \
  --choice now='Now' \
  --choice next-window='Next maintenance window'
```

A Task-originated `@owner` or `@admin` Space Chat mention also enters the shared Inbox. Keep routine peer chatter out of the Inbox so attention waits stay meaningful. See [Space Chat and Unified messages](../architecture/collaboration.md#space-chat-and-unified-messages).

### 5. Rotate standing reviewers at five Rounds or fewer

Keep one standing `reviewer` Task per Space or reviewer Worker, create it from the Role, and send review requests to `@role:reviewer`:

```bash
myrlet --json submit --space project --role reviewer \
  --tag review \
  --title 'Standing reviewer' \
  --prompt 'Review changes handed off through Space Chat at the exact revision named. Record the verdict in result.md; do not merge.'
```

Inspect its Round count before extending it:

```bash
myrlet rounds '<reviewer-id>'
```

When the standing reviewer reaches five Rounds, close it after the current review and submit a fresh reviewer Task from the same Role. Rotating at five Rounds or fewer prevents context and cache read costs from growing without bound while preserving the same SOP and routing defaults. If the reviewer is idle and its review is complete, `myrlet close '<reviewer-id>'` drains and finishes it.

## Verify the setup

Confirm the Space, Prompts, and Roles exist and read the current project documents:

```bash
myrlet list spaces
myrlet list prompts
myrlet list roles
myrlet show prompt:space:project
myrlet show doc:space:project:memory
myrlet show doc:space:project:board
```

When the Prompt texts and Role definitions look right, submit a small test Task from one Role and confirm it becomes `queued`, claims, and produces a Result. The first claim snapshots the Hub, Space, and Worker Prompts, so later edits are visible only to new claims.

## Related guides

- [Hub and Worker management](hub-worker-management.md) covers Space grants, Prompt management, and named Prompts.
- [Task workflow](tasks.md) covers drafts, dependencies, bundles, Rounds, and live control.
- [Owner Agent guide](agent-integration.md) covers watch loops, review handoffs, and Inbox decisions.
- [Worker Harness Execution](worker-harness-execution.md) covers the harness side of reading Context and reporting Progress and Results.
