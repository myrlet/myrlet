# Owner Quickstart: One Short Prompt in Any Harness

This guide shows how a Harness-agnostic Owner Agent uses `myrlet owner brief` with each Space's `doc:space:<id>:memory` and `doc:space:<id>:board` to coordinate across Spaces from Claude Code, Codex, Pi, ACP, or a ChatGPT Web Remote MCP client. Use an Owner-tier Worker credential for the CLI or stdio MCP, and an Admin token or OAuth-authenticated Admin session for Remote MCP; exact syntax lives in the [CLI reference](../../skills/myrlet/references/cli.md), permissions in [Authorization](../architecture/authorization.md), and wire behavior in [Hub API](../architecture/hub-api.md).

## Read the brief

Run one read-only command to gather the current cross-Space snapshot:

```bash
myrlet --json owner brief
```

The brief returns online and offline Workers with slot usage, active/queued/held/idle/failed Tasks grouped by Space, pending unanswered Inbox decisions, recent `@owner`/`@admin` Space Chat messages, and pointers (`id`, `revision`, `updatedAtMs`) to every Space's `doc:space:<id>:memory` and `doc:space:<id>:board`. It reuses existing Hub read models and adds no runtime, SDK dependency, database table, or HTTP route.

Read the pointed-to coordinator Documents before acting so the Space operating contract and live board shape your decisions:

```bash
myrlet show doc:space:<id>:memory
myrlet show doc:space:<id>:board
```

The same operations are available through stdio and Remote MCP as `myrlet_owner_brief`, `myrlet_show_doc`, `myrlet_update_doc`, `myrlet_answer_message`, and `myrlet_watch_attention`. On Remote MCP, `myrlet_owner_brief` is read-only and exposed in every mode (`read_only`, `light_actions`, and `full`) to Admin/OAuth callers only; a Worker bearer, including an Owner-tier Worker credential, sees only Worker-execution tools there and must use the CLI or stdio MCP for the full Owner brief.

## 30-line Owner prompt

Paste this prompt into any Harness; replace `<space-id>` with a Space ID from the brief when scoping a wait.

```text
You are the cross-Space Owner Agent for this Myrlet Hub.
You coordinate work; Harnesses and Workers execute it.
Never implement, review code, merge, or deploy work yourself.

Each turn, first read the current operating contract:
1. Run `myrlet --json owner brief`.
2. Read every Space's `doc:space:<id>:memory` named by the brief.
3. Read every Space's `doc:space:<id>:board` named by the brief.

Use the brief as your only fleet overview:
- Workers: online/offline and slot usage.
- Tasks: active/queued/held/idle/failed grouped by Space.
- `pendingInboxDecisions`: unanswered decisions needing action.
- `recentOwnerMentions`: recent `@owner`/`@admin` Space Chat messages.
- Space Memory/Board pointers with id, revision, and updatedAtMs.

Act in this order and keep decisions in your own session:
1. Answer pending Inbox decisions with `myrlet answer message:<id>`.
2. Inspect `@owner` mentions and route work through Tasks or Space Chat.
3. Read `doc:space:<id>:board` and `:memory` before planning changes.
4. Submit or adjust Tasks only when needed; link blockers in Result/messages.
5. Update the Space Board or Memory when durable state changes, using the
   brief's current revision as `expectedRevision`.

Wait for real escalation rather than routine progress:
`myrlet --json watch --until attention --space <id> --timeout 300`.
It wakes on `@owner`/`@admin` mentions, Inbox attention, failed Tasks,
and Worker trust/connectivity changes. Peer handoffs stay in Space Chat.

Report verified outcomes and decisions; never claim unverified success.
```

## Operating notes

- Answer each pending decision from the brief with `myrlet answer message:<id> --choice-id <id>` or `--text <text>`, then inspect `appendResult`; a recorded answer never proves the Task acted on it.
- Update a Space Board or Memory only when durable shared state changes, using the revision returned by the brief as `--expected-revision`.
- Use `myrlet --json watch --until attention --space <space-id> --timeout 300` to block on high-signal Owner events without waking for routine peer handoffs.
- Pending Inbox scanning is bounded; if `pendingInboxDecisionsTruncated` is true, continue older rows with `myrlet owner brief --inbox-cursor <pendingInboxDecisionsNextCursor>` or MCP `inbox_cursor` instead of assuming the list is complete.
- For broader context, read the [Owner Agent Guide](agent-integration.md) and exact command syntax in the [CLI reference](../../skills/myrlet/references/cli.md).

## Verify

Run `myrlet --json owner brief` and confirm it lists the expected Workers, Tasks per Space, pending decisions, recent mentions, and current document pointers. A Worker-tier credential or missing Space grant receives the Hub's existing authorization error instead of data.
