/**
 * The Inspector slot of the workspace: a resize handle, an optional scrim on narrow
 * screens, and either the selected Task's detail or the workspace overview.
 *
 * Kept out of `AuthenticatedWorkspace` so the shell composes panels instead of holding
 * every panel's markup. The scrim is presented as a pointer-only sibling, never a parent
 * wrapper, so it can never swallow the panel's own close control.
 */

import { useEffect, useRef, useState } from "react";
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
import type { DetailTab } from "./TaskDetailPanel";
import type { TaskReportView } from "./TaskReportPane";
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
  taskLabels,
  workerOnline,
  onOpenWorker,
  onOpenReport,
  returnTask = null,
  onReturnTask,
  onExploreRelations,
  onLocateInList,
}: InspectorSlotProps) {
  const [activeTab, setActiveTab] = useState<DetailTab>("overview");
  const [wideActivitySeq, setWideActivitySeq] = useState<number | null>(null);
  const readingScrollRef = useRef<Record<DetailTab, number>>({
    overview: 0,
    activity: 0,
  });
  useEffect(() => {
    setActiveTab("overview");
    setWideActivitySeq(null);
    readingScrollRef.current = { overview: 0, activity: 0 };
  }, [selectedTaskId]);

  useEffect(() => {
    if (!inspector.expanded) return;
    const onKeyDown = (event: KeyboardEvent): void => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      inspector.collapse();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [inspector.collapse, inspector.expanded]);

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
            taskLabels={taskLabels}
            workerOnline={workerOnline}
            workers={workers}
            onOpenWorker={onOpenWorker}
            onOpenReport={onOpenReport}
            returnTask={returnTask}
            onReturnTask={onReturnTask}
            onExploreRelations={onExploreRelations}
            onLocateInList={onLocateInList}
            expanded
            onToggleExpanded={inspector.collapse}
            activeTab={activeTab}
            onTabChange={setActiveTab}
            restoreScrollTop={readingScrollRef.current[activeTab]}
            onScrollPositionChange={(tab, top) => {
              readingScrollRef.current[tab] = top;
            }}
            wideActivitySeq={wideActivitySeq}
            onOpenWideActivity={(seq) => {
              setActiveTab("activity");
              setWideActivitySeq(seq);
              inspector.expand();
            }}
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
            taskLabels={taskLabels}
            workerOnline={workerOnline}
            workers={workers}
            onOpenWorker={onOpenWorker}
            onOpenReport={onOpenReport}
            returnTask={returnTask}
            onReturnTask={onReturnTask}
            onExploreRelations={onExploreRelations}
            onLocateInList={onLocateInList}
            expanded={false}
            onToggleExpanded={inspector.expand}
            activeTab={activeTab}
            onTabChange={setActiveTab}
            restoreScrollTop={readingScrollRef.current[activeTab]}
            onScrollPositionChange={(tab, top) => {
              readingScrollRef.current[tab] = top;
            }}
            wideActivitySeq={wideActivitySeq}
            onOpenWideActivity={(seq) => {
              setActiveTab("activity");
              setWideActivitySeq(seq);
              inspector.expand();
            }}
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
