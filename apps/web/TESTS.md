# Frontend test boundary

`npm test` is the active Vitest suite (`src/**/*.{test,spec}.{ts,tsx}`). It runs
in CI from `.github/workflows/ci.yml`. There is no second, parallel suite.

## Active coverage

| Area | Files |
| --- | --- |
| Transport | `src/api/events.test.ts` (live SSE headers, frame parsing and session rejection), `src/api/client.test.ts`, `src/api/tasks.test.ts` (opaque list continuation, byte-limited pages) |
| Session and refresh | `src/state/useHub.test.tsx` (session establishment, subscribe-before-read, reconnect and visibility refresh, SSE invalidation scope, `task.updated` Tree refresh, coalescing, retry, auth failure), `src/state/useSnapshotRefresh.test.tsx` (intent merging and retry scope) |
| Rounds | `src/state/useRoundHistory.test.tsx` (ascending pages, Load more, head re-read on derived stats, session fence, Round detail), `src/components/taskDetail/RoundHistoryView.test.tsx` (Open vs settled labels, real detail plan/result, round-filtered Activity, native parent indentation), `src/model/taskRounds.test.ts` (active vs elapsed time, Idle/Closing wording, outcome labels) |
| Lifecycle facts | `src/model/taskLifecycle.test.ts` (Starting/Running/Idle/Closing signals, stale control vs current connection, protected claims, unknown usage) |
| Authorization | `src/state/useSecurityTrust.test.tsx` (confirmed/denied/unknown Admin authority, 403 vs transient, session fence), connect authority cases in `useHub.test.tsx`, Owner/Admin behavior in `AuthenticatedWorkspace.test.tsx`, `useWorkspaceStore.test.ts`, `shared/ui/primitives.test.tsx` |
| Selected Task | `src/state/useTaskDetail.test.tsx` (request fencing, abort, full-vs-detail cancellation, tree convergence, 401), `src/state/useTaskActivity.test.tsx` (byte-limited paging, late observations, same-seq correction, failure retry, session/selection fences) |
| Space model | `src/state/useWorkspaceModel.test.tsx` (ancestor context under status/Active narrowing), `src/state/useTaskSpaces.test.tsx`, `src/state/ActivityUiCacheContext.test.tsx` (Workspace-scoped UI state) |
| Shared wire data | `src/test/protocolContract.test.ts` and `crates/protocol/tests/web_contract.rs` check the same Task, Round, Activity, Worker and event contracts. The Web test uses canonical inline samples in `src/test/roundContractFixtures.ts` while the protocol team owns `fixtures/protocol/`. |
| Pure rules | `src/model/taskFilters.test.ts`, `src/model/taskTree.test.ts`, `src/model/taskResult.test.ts`, `src/model/taskDeliverables.test.ts`, `src/model/workerPresence.test.ts`, `src/model/workerMetrics.test.ts` (reporting gaps), `src/state/activityEvents.test.ts` |
| UI surfaces | Board (`TaskGraphView.test.tsx`, `spatialLayout.test.ts`, `atlas/AtlasTaskNode.test.tsx`), List (`workspace/TaskListPanel.test.tsx`), Task detail (`TaskWorkbench.test.tsx`, `WorkbenchShell.test.tsx`, `ActivityTabView.test.tsx`, `TaskDeliverables.test.tsx`), Workers (`WorkersView.test.tsx`, `WorkersWorkbench.test.tsx` for modal focus, pairing validation, editing, rotate/revoke confirmation, read-only, `workers/ByWorkerCanvas.test.tsx` for the read-only swimlanes, Idle occupancy and compact capacity header), settings (`CapabilitiesPanel.test.tsx` for Admin-only writes), scoped Prompts (`prompts/PromptScopeTree.test.tsx` for one-row-per-scope IDs and states, `prompts/PromptsModal.test.tsx` for preview/create/edit/delete and Hub errors), workspace shell (`AuthenticatedWorkspace.test.tsx`, `useWorkspaceStore.test.ts`, `shared/ui/primitives.test.tsx`), modals (`ShortcutsModal.test.tsx`), error recovery (`ErrorBoundary.test.tsx`) |

## Parked suite triage

The former `tests-pending/` tree could not run (`test:pending` selected no files,
because the Vitest include did not cover it) and its files still imported from
the pre-move `src/__tests__/` layout. It also asserted removed UI (command
palette, `.filter-bar`, `.status-bar`, `.detail-pane`, the old Result preview).
It was triaged rather than deleted wholesale:

- **Recovered and updated** for the current modules: SSE transport and health
  (`api/`), Activity-event routing, filter/tree rules, Worker presence, selected
  Task detail, and Activity paging. The follow-up review also recovered the
  Workers drawer's focus, pairing, editing, destructive-confirmation, and
  read-only coverage.
- **Removed as obsolete**: App-level suite for the removed command palette and
  old filter/status bars, the old Result preview/reader, and component tests
  whose components or props no longer exist.

New regression tests for the frontend audit (Snapshot freshness, List ancestor
context, Activity focus idempotency, Result/Summary separation, bounded reads,
Board fly-to/columns, modal focus, Worker presence text, cache lifecycle) and
its follow-up (`task.updated` Tree scope, full-vs-detail cancellation, Admin
authorization, refresh intent merging, cancellation-reason negative caching)
live beside the code they cover.
