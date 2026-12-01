/**
 * The Inspector slot of the workspace: a resize handle, an optional scrim on narrow
 * screens, and either the selected Task's detail or the workspace overview.
 *
 * Kept out of `AuthenticatedWorkspace` so the shell composes panels instead of holding
 * every panel's markup. The scrim is presented as a pointer-only sibling, never a parent
 * wrapper, so it can never swallow the panel's own close control.
 */

import type { CSSProperties, RefObject } from "react";

import type { HubClient } from "../api/client";
import type {
  SnapshotTaskSummary,
  TaskRecord,
  TaskTreeResponse,
  WorkerRecord,
} from "../api/types";
import type { ActivityHint } from "../state/useTaskActivity";
import {
  INSPECTOR_MAX_WIDTH,
  INSPECTOR_MIN_WIDTH,
  useInspectorPanel,
} from "../state/useInspectorPanel";
import { TaskDetailPanel } from "./TaskDetailPanel";
import { WorkspaceInspector } from "./WorkspaceInspector";

export interface InspectorSlotProps {
  readonly inspector: ReturnType<typeof useInspectorPanel>;
  readonly selectedTaskId: string | null;
  readonly selectedSummary: SnapshotTaskSummary | null;
  readonly selectedTask: TaskRecord | null;
  readonly selectedTree: TaskTreeResponse | null;
  readonly loading: boolean;
  readonly error: string | null;
  readonly tasks: readonly SnapshotTaskSummary[];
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
  readonly activityHint?: ActivityHint | null;
  /** Display labels keyed by Worker id. */
  readonly workerLabels?: ReadonlyMap<string, string>;
  /** Opens the Workers surface focused on a Worker. */
  readonly onOpenWorker?: (workerId: string) => void;
}

export function InspectorSlot({
  inspector,
  selectedTaskId,
  selectedSummary,
  selectedTask,
  selectedTree,
  loading,
  error,
  tasks,
  workers,
  onSelectTask,
  onClearSelection,
  onCopyText,
  onRetrySelected,
  onDismissError,
  onOpenWorkers,
  clientRef,
  activityHint = null,
  workerLabels,
  onOpenWorker,
}: InspectorSlotProps) {
  if (!inspector.open) {
    return null;
  }

  /* Workbench mode is a centered modal with its own backdrop, so it replaces
     the peek drawer rather than sitting beside it. */
  if (inspector.expanded && selectedTaskId !== null) {
    return (
      <>
        <button
          type="button"
          className="workbench-scrim"
          tabIndex={-1}
          aria-hidden="true"
          onClick={inspector.collapse}
        />
        <div
          ref={inspector.panelRef}
          className="inspector-slot inspector-slot-workbench"
          role="dialog"
          aria-modal="true"
          aria-label="Task detail workbench"
          tabIndex={-1}
        >
          <TaskDetailPanel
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
            activityHint={activityHint}
            workerLabels={workerLabels}
            onOpenWorker={onOpenWorker}
            expanded
            onToggleExpanded={inspector.collapse}
          />
        </div>
      </>
    );
  }

  return (
    <>
      {/* Narrow screens: a sibling scrim behind the panel, never a child that could
          swallow the panel's own close button. Pointer-only; keyboard users close with
          the panel's close button or Escape. */}
      <button
        type="button"
        className="inspector-scrim"
        tabIndex={-1}
        aria-hidden="true"
        onClick={selectedTaskId !== null ? onClearSelection : inspector.close}
      />
      <div
        ref={inspector.panelRef}
        className="inspector-slot"
        style={{ "--inspector-width": `${inspector.width}px` } as CSSProperties}
        tabIndex={-1}
      >
        {/* The grab strip rides the panel's own left edge, inside the padding, so
            it can never cover a title or the close control. */}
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
        {selectedTaskId !== null ? (
          <TaskDetailPanel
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
            activityHint={activityHint}
            workerLabels={workerLabels}
            onOpenWorker={onOpenWorker}
            expanded={false}
            onToggleExpanded={inspector.expand}
          />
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
