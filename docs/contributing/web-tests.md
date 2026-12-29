# Frontend test boundary

Run `npm --prefix apps/web test` from the repository root. It runs the browser-independent
geometry harness unit suite (`geometry/suite.test.mjs`) and then the active Vitest suite
(`src/**/*.{test,spec}.{ts,tsx}` under `apps/web/`). CI runs it on the Web path.
The separate browser geometry check below is opt-in, not another Vitest suite.

## Active coverage

| Area | Files |
| --- | --- |
| Transport | `src/api/events.test.ts` (live SSE headers, frame parsing and session rejection), `src/api/client.test.ts`, `src/api/tasks.test.ts` (opaque list continuation, byte-limited pages) |
| Session and refresh | `src/state/useHub.test.tsx` (session establishment, subscribe-before-read, reconnect and visibility refresh, SSE invalidation scope, `task.updated` Tree refresh, coalescing, retry, auth failure), `src/state/useSnapshotRefresh.test.tsx` (intent merging and retry scope) |
| Rounds | `src/state/useRoundHistory.test.tsx` (pagination, refresh and session fences), `src/components/taskDetail/RoundComparison.test.tsx` (reported metrics and file provenance), `src/model/taskRounds.test.ts` (timing and outcome labels) |
| Lifecycle facts | `src/model/taskLifecycle.test.ts` (Starting/Running/Idle/Closing signals, stale control vs current connection, protected claims, unknown usage) |
| Authorization | `src/state/useSecurityTrust.test.tsx` (confirmed/denied/unknown Admin authority, 403 vs transient, session fence), connect authority cases in `useHub.test.tsx`, workspace behavior in `AuthenticatedWorkspace.test.tsx`, `useWorkspaceStore.test.ts`, `shared/ui/primitives.test.tsx` |
| Selected Task | `src/state/useTaskDetail.test.tsx` (request fencing, abort, full-vs-detail cancellation, tree convergence, 401), `src/state/useTaskActivity.test.tsx` (byte-limited paging, late observations, same-seq correction, failure retry, session/selection fences) |
| Space model | `src/state/useWorkspaceModel.test.tsx` (ancestor context under status/Active narrowing), `src/state/useTaskSpaces.test.tsx`, `src/state/ActivityUiCacheContext.test.tsx` (Workspace-scoped UI state) |
| Shared wire data | `src/test/protocolContract.test.ts` and `crates/protocol/tests/web_contract.rs` check the same Task, Round, Activity, Inbox, Worker, Space, Prompt, Capability and event fixtures under `src/test/fixtures/protocol/`. |
| Pure rules | `src/model/taskFilters.test.ts`, `src/model/taskTree.test.ts`, `src/model/taskResult.test.ts`, `src/model/taskDeliverables.test.ts`, `src/model/workerPresence.test.ts`, `src/model/workerMetrics.test.ts` (reporting gaps), `src/state/activityEvents.test.ts` |
| UI surfaces | Board (`TaskGraphView.test.tsx`, `spatialLayout.test.ts`, `atlas/AtlasTaskNode.test.tsx`), List (`workspace/TaskListPanel.test.tsx`), Task detail (`TaskWorkbench.test.tsx`, `WorkbenchShell.test.tsx`, `ActivityTabView.test.tsx`, `TaskDeliverables.test.tsx`), Workers (`WorkersView.test.tsx`, `WorkersWorkbench.test.tsx` for modal focus, pairing validation, editing, rotate/revoke confirmation, read-only, `workers/ByWorkerCanvas.test.tsx` for the read-only swimlanes, Idle occupancy and compact capacity header), settings (`CapabilitiesPanel.test.tsx` for Admin-only writes), scoped Prompts (`prompts/PromptScopeTree.test.tsx` for one-row-per-scope IDs and states, `prompts/PromptsModal.test.tsx` for preview/create/edit/delete and Hub errors), workspace shell (`AuthenticatedWorkspace.test.tsx`, `useWorkspaceStore.test.ts`, `shared/ui/primitives.test.tsx`), modals (`ShortcutsModal.test.tsx`), error recovery (`ErrorBoundary.test.tsx`) |

## Workspace inspection

- `src/components/SpacePicker.test.tsx` and `src/components/workers/SlotTimeline.test.tsx` distinguish live, offline and historical observations. `src/state/dispatchReads.test.tsx` checks pagination, stale reads and session changes.
- `src/components/taskDetail/ActivityTabView.test.tsx` and `src/components/taskDetail/TaskDeliverables.test.tsx` cover the Activity view and attachment handling.
- `src/components/AdminAccessPanel.test.tsx` covers scoped issuance and revocation. Check `src/state/useInbox.test.tsx` and `src/components/InboxWorkbench.test.tsx` for answer/read races, `src/components/collaboration.test.tsx` for Space interactions, and `src/components/WebhooksPanel.test.tsx` for delivery failures and receipts.

## Geometry check

After installing Web dependencies, use Ego Lite with `ego-browser` on `PATH`. No Hub is needed. From the repository root:

```bash
npm --prefix apps/web run test:geometry -- --help
npm --prefix apps/web run test:geometry
# Focus one scenario group:
npm --prefix apps/web run test:geometry -- --width 768 --theme dark --group task
```

The [runner](../../apps/web/geometry/run.mjs) reuses a matching Vite fixture at `127.0.0.1:5192/geometry/` or starts a temporary one. Leave unrelated listeners alone. By default it checks 1440, 768 and 390 px in light and dark. Exit `0` means success, `1` a failed scenario, `2` an argument or environment error. Report the selected matrix separately from Vitest and manual inspection; help output is not a geometry pass.
