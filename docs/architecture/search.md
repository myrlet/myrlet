# Full-Text Search

Full-text search is a read-only projection over existing Hub data, backed by SQLite FTS5 with
no external service or dependency. It never becomes a second source of truth and never adds a
write path: the owning tables remain authoritative, and the index follows their committed
changes.

## Indexed Scope

Three external-content FTS5 virtual tables index only the following fields:

| Index | Source | Indexed columns |
| --- | --- | --- |
| `task_search` | `tasks` | `title`, `deliverable_result_markdown` |
| `message_search` | `messages` where `visibility = 'space'` | `markdown` |
| `document_search` | `documents` | `markdown` |

Credentials, tokens, hashes, verifiers, prompts, Task prompts, Activity, archives, Artifacts,
and `inbox_only` messages are never indexed. There is no separate search corpus or metadata
store; results are joined back to their source row for Space and timestamp facts.

## Incremental Synchronization

SQLite triggers maintain each index inside the same transaction as the owning write:

- `tasks` insert, delete, and updates to `title` or `deliverable_result_markdown` refresh
  `task_search`. A Task Result replacement or clear is therefore searchable immediately.
- `messages` insert, delete, and updates to `markdown` or `visibility` refresh `message_search`
  only for `visibility = 'space'` rows; `inbox_only` rows stay outside the index.
- `documents` insert, delete, and updates to `markdown` refresh `document_search`. Space
  cascade deletes remove the Space's message and Document index entries through the same
  delete triggers.

There is no background reconciler, queue, or manual reindex route. An existing database at
the preceding schema shape gains the three FTS5 tables, their triggers, and a one-transaction
backfill of existing rows; the backfill indexes only `visibility = 'space'` messages. A
maintenance `VACUUM` performed by Hub-local retention pruning first persists a pending-rebuild
marker in `search_state`; after `VACUUM`, one transaction rebuilds `task_search` and
`document_search`, clears and repopulates `message_search` only from `visibility = 'space'`
rows, and clears the marker. Hub initialization completes any pending rebuild before serving
requests, so a crash between `VACUUM` and rebuild completion cannot leave persistent rowid
misalignment or Inbox-only tokens in the index. The schema cutover is owned by
[Storage — Schema cutover](storage.md#schema-cutover).

## Query Semantics

`GET /v1/search` accepts exactly these query parameters; an unknown, repeated, or out-of-range
parameter is `400 InvalidInput` and is never clamped:

| Parameter | Rule |
| --- | --- |
| `q` | Required. Trimmed nonblank query of 1–256 UTF-8 bytes. Whitespace-separated terms are all required (AND); each term is matched as a quoted literal, so caller punctuation never acts as FTS5 operators. |
| `spaceId` | Optional exact Space filter. A missing Space, or a Space the caller may not read, is `404 NotFound`. |
| `kind` | Optional `task`, `message`, or `doc` filter. |
| `limit` | Optional result count, 1–100, default 20. |

The response is `{ results: [SearchResult] }`. Admin and Owner-tier global callers are
ordered by FTS5 relevance (`bm25`) within each kind, then descending timestamp, ascending ID,
and ascending kind; when kinds are merged, per-kind `bm25` scores are compared directly, so
cross-kind relevance is approximate. A `worker`-tier caller is ordered deterministically by
descending timestamp, ascending ID, and ascending kind; that ordering depends only on visible
rows, so unreadable Spaces' corpus statistics cannot influence ordering or `limit` truncation.
Each `SearchResult` carries:

- `kind` — `task`, `message`, or `doc`.
- `id` — the Task ID, `msg_...` message ID, or Document slot ID.
- `spaceId` — the owning Space, or `null` for `hub:memory`.
- `snippet` — a bounded FTS5 snippet (12 tokens) with matched terms wrapped in `<mark>` and
  `</mark>` and an ellipsis marker where text is elided. It preserves source Markdown/HTML
  text, so consumers must treat it as untrusted text and escape it before HTML rendering.
- `timestampMs` — Task `updatedAtMs`, message `createdAtMs`, or Document `updatedAtMs`.

## Authorization

Any authenticated tier may call `GET /v1/search`, and the existing read boundaries apply to
every result before ranking and truncation. A Worker's ranking never reads corpus statistics
from unreadable Spaces:

- Admin and Owner-tier Workers search every indexed Task, Space Chat message, and Coordinator
  Document.
- A `worker`-tier credential sees only Tasks it may read (a readable Space, or its own claimed
  Task in any claim state), only messages in Spaces it may read, and no Coordinator Documents.
  Requesting `kind=doc` as an ordinary Worker is `403 Forbidden`; omitting `kind` silently
  excludes Documents rather than revealing their existence.
- Space visibility uses the same Space grant rules as Task and Space Chat reads, including the
  implicit approved-Worker `general` grant. A Worker's own claim keeps its Task searchable
  after a Space grant is revoked, while that Space's messages and Documents stay concealed.

Search results never include credential or token material, and indexing never changes the
authorization of the source routes.

## CLI

`myrlet search <query> [--space <id>] [--kind task|message|doc] [--limit <n>] [--json]` is the
CLI surface over `GET /v1/search`. It requires a Worker, Owner, or Admin credential, performs
no mutation, and accepts no idempotency key. `--json` prints the `SearchResponse` object;
human output prints each result's kind, ID, Space, timestamp, and highlighted snippet.

## Non-Goals

Search adds no write or reindex route, ranking or tokenizer configuration, saved searches,
fuzzy matching, query language beyond literal AND terms, cross-Hub indexing, or search over
credentials, prompts, Activity, archives, Artifacts, or `inbox_only` messages.
