# Frontend test boundary

`npm test` is the active Vitest suite (`src/**/*.{test,spec}.{ts,tsx}`). It runs
in CI from `.github/workflows/ci.yml`. There is no second, parallel suite.

## Active coverage

| Area | Files |
| --- | --- |
| Transport | `src/api/events.test.ts` (SSE headers, frame parsing, 401/410 outcomes), `src/api/health.test.ts` |
| Session and refresh | `src/state/useHub.test.tsx` (Snapshot ordering, SSE invalidation scope, coalescing, retry, auth failure, settings independence), `src/state/useHub.session.test.tsx` |
| Selected Task | `src/state/useTaskDetail.test.tsx` (request fencing, abort, tree scope, 401), `src/state/useTaskActivity.test.tsx` (paging, same-seq correction, failure retry, session/selection fences), `src/state/useCancelReasons.test.tsx` (dedup, concurrency cap, reuse, retry) |
| Workspace model | `src/state/useWorkspaceModel.test.tsx` (ancestor context under status/Active narrowing), `src/state/useTaskWorkspaces.test.tsx`, `src/state/ActivityUiCacheContext.test.tsx` (Workspace-scoped UI state) |
| Pure rules | `src/model/taskFilters.test.ts`, `src/model/taskTree.test.ts`, `src/model/taskResult.test.ts`, `src/model/taskDeliverables.test.ts`, `src/model/workerPresence.test.ts`, `src/state/activityEvents.test.ts` |
| UI surfaces | Board (`TaskGraphView.test.tsx`, `spatialLayout.test.ts`, `atlas/AtlasTaskNode.test.tsx`), List (`OutlineRow.test.tsx`), Task detail (`TaskDetailPanel.test.tsx`, `UnifiedTaskPanel.test.tsx`, `ActivityTabView.test.tsx`, `TaskReportPane.test.tsx`, `TaskDeliverables.test.tsx`), Workers (`WorkersView.test.tsx`), workspace shell (`AuthenticatedWorkspace.test.tsx`), modals (`ShortcutsModal.test.tsx`), error recovery (`ErrorBoundary.test.tsx`) |

## Parked suite triage

The former `tests-pending/` tree could not run (`test:pending` selected no files,
because the Vitest include did not cover it) and its files still imported from
the pre-move `src/__tests__/` layout. It also asserted removed UI (command
palette, `.filter-bar`, `.status-bar`, `.detail-pane`, the old Result preview).
It was triaged rather than deleted wholesale:

- **Recovered and updated** for the current modules: SSE transport and health
  (`api/`), Activity-event routing, filter/tree rules, Worker presence, selected
  Task detail, and Activity paging.
- **Removed as obsolete**: App-level suite for the removed command palette and
  old filter/status bars, the old Result preview/reader, and component tests
  whose components or props no longer exist.

New regression tests for the frontend audit (Snapshot freshness, List ancestor
context, Activity focus idempotency, Worker administration independence,
Result/Summary separation, bounded reads, Board fly-to/columns, modal focus,
Worker presence text, and cache lifecycle) live beside the code they cover.
