/**
 * Hover popover binding for the existing Task detail panel.
 *
 * The popover owns its own `useTaskDetail` read so hovering never disturbs the
 * workspace Inspector's selection. It selects the hovered Task once, keeps the
 * last known detail while a background refresh runs, and lets the hook fence
 * every in-flight read when the popover unmounts. Rendering is delegated
 * unchanged to `TaskDetailPanel`, including its in-panel Raw Logs dialog.
 */

import { useEffect, useRef } from "react";

import type { HubClient } from "../api/client";
import type { SnapshotTaskSummary } from "../api/types";
import { useTaskDetail } from "../state/useTaskDetail";
import { TaskDetailPanel } from "./TaskDetailPanel";
import type { TaskDetailPanelProps } from "./TaskDetailPanel";

export type HoverTaskDetailProps = Omit<
  TaskDetailPanelProps,
  | "selectedTaskId"
  | "task"
  | "tree"
  | "loading"
  | "error"
  | "onRetry"
  | "onDismissError"
  | "summary"
> & {
  readonly summary: SnapshotTaskSummary;
  readonly onAuthFailure: (client: HubClient) => void;
};

export function HoverTaskDetail({
  summary,
  onAuthFailure,
  ...panelProps
}: HoverTaskDetailProps) {
  const { clientRef } = panelProps;
  const {
    selectedTask,
    selectedTree,
    detailLoading,
    detailError,
    selectTask,
    retrySelected,
    clearDetailError,
    refreshSelected,
  } = useTaskDetail({ clientRef, onAuthFailure });

  const { id, updatedAtMs, activityCount } = summary;
  const stamp = `${updatedAtMs}:${activityCount}`;

  const lastStamp = useRef(stamp);
  useEffect(() => { void selectTask(id); }, [id, selectTask]);
  useEffect(() => {
    if (lastStamp.current === stamp) return;
    lastStamp.current = stamp;
    void refreshSelected();
  }, [stamp, refreshSelected]);

  return (
    <TaskDetailPanel
      {...panelProps}
      summary={summary}
      selectedTaskId={id}
      task={selectedTask}
      tree={selectedTree}
      loading={detailLoading}
      error={detailError}
      onRetry={retrySelected}
      onDismissError={clearDetailError}
    />
  );
}
