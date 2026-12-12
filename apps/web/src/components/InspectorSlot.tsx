/**
 * The Inspector slot of the workspace: a resize handle, an optional scrim on narrow
 * screens, and either the selected Task's detail or the workspace overview.
 *
 * Kept out of `AuthenticatedWorkspace` so the shell composes panels instead of holding
 * every panel's markup. The scrim is presented as a pointer-only sibling, never a parent
 * wrapper, so it can never swallow the panel's own close control.
 */

import { useEffect, useRef } from "react";
import type { CSSProperties, RefObject } from "react";
import { ArrowUpRight, Server, X } from "lucide-react";

import type { HubClient } from "../api/client";
import type {
  SnapshotTaskSummary,
  TaskRecord,
  TaskTreeResponse,
  WorkerRecord,
} from "../api/types";
import { EXECUTOR_KIND_LABELS, formatRelativeTime } from "../format";
import { isWorkerOnline, workerLabel } from "../model/workerPresence";
import type { ActivityHint } from "../state/useTaskActivity";
import {
  INSPECTOR_MAX_WIDTH,
  INSPECTOR_MIN_WIDTH,
  useInspectorPanel,
} from "../state/useInspectorPanel";
import { useEscapeLayer } from "../state/useEscapeLayer";
import { trapTabKeyDown } from "../state/useModalFocus";
import { TaskDetailPanel } from "./TaskDetailPanel";
import type { TaskReportView } from "./TaskReportPane";
import { WorkspaceInspector } from "./WorkspaceInspector";

export interface InspectorSlotProps {
  readonly inspector: ReturnType<typeof useInspectorPanel>;
  readonly fromHistory?: boolean;
  readonly selectedTaskId: string | null;
  readonly selectedSummary: SnapshotTaskSummary | null;
  readonly selectedTask: TaskRecord | null;
  readonly selectedTree: TaskTreeResponse | null;
  readonly loading: boolean;
  readonly error: string | null;
  readonly tasks: readonly SnapshotTaskSummary[];
  readonly tasksTruncated?: boolean;
  /** Every loaded Task, not just the current Space; relations may cross Spaces. */
  readonly relationTasks?: readonly SnapshotTaskSummary[];
  readonly workers: readonly WorkerRecord[];
  readonly onSelectTask: (taskId: string) => void;
  readonly onClearSelection: () => void;
  readonly onCopyText: (label: string, text: string) => void;
  readonly onRetrySelected: () => void;
  readonly onDismissError: () => void;
  readonly onOpenWorkers: () => void;
  /** The live Hub session client, so Task Detail can page Activity. */
  readonly clientRef: RefObject<HubClient | null>;
  /** Latest `task.activity` hint, so the open Activity tab can re-read itself. */
  readonly hubConnected?: boolean;
  readonly activityHint?: ActivityHint | null;
  /** Display titles keyed by Task id from the loaded Snapshot. */
  readonly taskLabels?: ReadonlyMap<string, string>;
  /** Current Worker presence keyed by Worker id. */
  readonly workerOnline?: ReadonlyMap<string, boolean>;
  /** Opens the Workers surface focused on a Worker. */
  readonly onOpenWorker?: (workerId: string) => void;
  readonly onOpenReport: (report: TaskReportView) => void;
  readonly returnTask?: { readonly id: string; readonly title: string } | null;
  readonly onReturnTask?: () => void;
  /** Opens the selected Task in Canvas for relationship exploration. */
  readonly onExploreRelations?: (taskId: string) => void;
  readonly onLocateInList?: (taskId: string) => void;
  /** Worker selected from Worker Slots lane header for Right Split Workbench detail. */
  readonly selectedWorker?: WorkerRecord | null;
  readonly onClearWorkerSelection?: () => void;
}

export function InspectorSlot({
  inspector,
  selectedTaskId,
  fromHistory,
  selectedSummary,
  selectedTask,
  selectedTree,
  loading,
  error,
  tasks,
  tasksTruncated = false,
  relationTasks,
  workers,
  onSelectTask,
  onClearSelection,
  onCopyText,
  onRetrySelected,
  onDismissError,
  onOpenWorkers,
  clientRef,
  activityHint = null,
  hubConnected = true,
  taskLabels,
  workerOnline,
  onOpenWorker,
  onOpenReport,
  returnTask = null,
  onReturnTask,
  onExploreRelations,
  onLocateInList,
  selectedWorker = null,
  onClearWorkerSelection,
}: InspectorSlotProps) {
  const readingScrollRef = useRef(0);
  useEffect(() => { readingScrollRef.current = 0; }, [selectedTaskId]);

  useEscapeLayer(inspector.expanded, () => {
    if (document.activeElement instanceof Element &&
        document.activeElement.closest('dialog[open], [aria-label="Task execution details"]')) {
      return;
    }
    inspector.collapse();
  });

  const showingWorker = selectedWorker !== null && selectedTaskId === null;
  const open = inspector.open || showingWorker;
  if (!open) {
    return null;
  }

  /* Focus Reader mode is a centered modal with its own backdrop; the Right Split
     Workbench sits cleanly beside the canvas on desktop without blocking it. */
  const expanded = inspector.expanded && selectedTaskId !== null;

  return (
    <>
      {expanded || inspector.narrow ? (
        <button
          type="button"
          className={expanded ? "workbench-scrim" : "inspector-scrim"}
          tabIndex={-1}
          aria-hidden="true"
          onClick={
            expanded
              ? inspector.collapse
              : showingWorker
                ? onClearWorkerSelection
                : selectedTaskId !== null
                  ? onClearSelection
                  : inspector.close
          }
        />
      ) : null}
      <div
        ref={inspector.panelRef}
        className={expanded ? "inspector-slot inspector-slot-workbench" : "inspector-slot"}
        style={
          expanded
            ? undefined
            : ({ "--inspector-width": `${inspector.width}px` } as CSSProperties)
        }
        role={expanded ? "dialog" : undefined}
        aria-modal={expanded ? "true" : undefined}
        aria-label={expanded ? "Task detail workbench" : undefined}
        tabIndex={-1}
        onKeyDown={(event) => {
          if (expanded) {
            trapTabKeyDown(inspector.panelRef.current, event);
          }
        }}
      >
        {/* The grab strip rides the panel's own left edge, inside the padding, so
            it can never cover a title or the close control. Its slot stays present
            (empty in workbench mode) so the panel below keeps its position. */}
        {expanded ? null : (
          <div
            className="resize-handle"
            data-floating="true"
            role="separator"
            aria-orientation="vertical"
            aria-label="Resize inspector"
            aria-valuemin={INSPECTOR_MIN_WIDTH}
            aria-valuemax={INSPECTOR_MAX_WIDTH}
            aria-valuenow={Math.round(inspector.width)}
            tabIndex={0}
            onPointerDown={inspector.beginResize}
            onKeyDown={inspector.resizeKeyDown}
          />
        )}
        {selectedTaskId !== null ? (
          <TaskDetailPanel
            fromHistory={fromHistory}
            selectedTaskId={selectedTaskId}
            summary={selectedSummary}
            task={selectedTask}
            tree={selectedTree}
            loading={loading}
            error={error}
            onClose={onClearSelection}
            onSelectTask={onSelectTask}
            onCopyText={onCopyText}
            onRetry={onRetrySelected}
            onDismissError={onDismissError}
            clientRef={clientRef}
            hubConnected={hubConnected}
            activityHint={activityHint}
            taskLabels={taskLabels}
            workerOnline={workerOnline}
            workers={workers}
            onInspectWorkers={() => {
              if (expanded) inspector.collapse();
              onOpenWorkers();
            }}
            onOpenWorker={onOpenWorker}
            onOpenReport={onOpenReport}
            returnTask={returnTask}
            onReturnTask={onReturnTask}
            onExploreRelations={onExploreRelations}
            onLocateInList={onLocateInList}
            snapshotTasks={relationTasks ?? tasks}
            snapshotTruncated={tasksTruncated}
            expanded={expanded}
            onToggleExpanded={expanded ? inspector.collapse : inspector.expand}
            restoreScrollTop={readingScrollRef.current}
            onScrollPositionChange={(top) => {
              readingScrollRef.current = top;
            }}
          />
        ) : showingWorker && selectedWorker ? (
          <aside className="detail-pane worker-workbench-pane" aria-label="Worker detail">
            <header className="detail-header worker-workbench-header">
              <div className="worker-workbench-title-group">
                <span className="workspace-context-kicker">WORKER</span>
                <h2 className="detail-title">{workerLabel(selectedWorker)}</h2>
              </div>
              <button
                type="button"
                className="icon-button"
                aria-label="Close Worker detail"
                onClick={onClearWorkerSelection}
              >
                <X size={15} strokeWidth={1.75} aria-hidden="true" />
              </button>
            </header>
            <div className="detail-body worker-workbench-body">
              <dl className="worker-quick-facts">
                <div>
                  <dt>Status</dt>
                  <dd>{isWorkerOnline(selectedWorker) ? "Online" : "Offline"}</dd>
                </div>
                <div>
                  <dt>Host / ID</dt>
                  <dd className="mono">{selectedWorker.workerId}</dd>
                </div>
                <div>
                  <dt>Slots</dt>
                  <dd className="tabular">
                    {selectedWorker.activeTasks} / {selectedWorker.inventory?.slots ?? 0} occupied
                  </dd>
                </div>
                <div>
                  <dt>Approval</dt>
                  <dd>{selectedWorker.approval}</dd>
                </div>
                <div>
                  <dt>Last seen</dt>
                  <dd>{formatRelativeTime(selectedWorker.lastSeenAtMs)}</dd>
                </div>
                <div>
                  <dt>Execution backends</dt>
                  <dd>
                    {selectedWorker.inventory?.executors.length ? (
                      selectedWorker.inventory.executors
                        .map((ex) =>
                          ex.models.length > 0
                            ? `${EXECUTOR_KIND_LABELS[ex.kind]} (${ex.models.join(", ")})`
                            : EXECUTOR_KIND_LABELS[ex.kind],
                        )
                        .join(" · ")
                    ) : (
                      <span className="muted">None reported</span>
                    )}
                  </dd>
                </div>
                <div>
                  <dt>Capabilities</dt>
                  <dd>
                    {selectedWorker.inventory?.capabilities.length ? (
                      <span className="worker-quick-caps">
                        {selectedWorker.inventory.capabilities.map((cap) => (
                          <span key={cap} className="capability-chip">
                            {cap}
                          </span>
                        ))}
                      </span>
                    ) : (
                      <span className="muted">None reported</span>
                    )}
                  </dd>
                </div>
              </dl>
              <button
                type="button"
                className="button button-sm button-primary"
                onClick={onOpenWorkers}
              >
                <Server size={13} strokeWidth={1.75} aria-hidden="true" />
                <span>Manage Worker &amp; Pairing</span>
                <ArrowUpRight size={13} strokeWidth={1.75} aria-hidden="true" />
              </button>
            </div>
          </aside>
        ) : (
          <WorkspaceInspector
            tasks={tasks}
            workers={workers}
            onSelectTask={onSelectTask}
            onOpenWorkers={onOpenWorkers}
            onClose={inspector.close}
          />
        )}
      </div>
    </>
  );
}
