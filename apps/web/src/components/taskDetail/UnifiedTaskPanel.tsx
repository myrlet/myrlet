import { useCallback, useEffect, useRef, useState } from "react";
import type { RefObject } from "react";

import type { HubClient } from "../../api/client";
import type { ArtifactMetadata, ProgressSummary, TaskRecord, TaskTreeResponse, WorkerRecord } from "../../api/types";
import { isWorkerOnline } from "../../model/workerPresence";
import type { ActivityHint } from "../../state/useTaskActivity";
import { PlanSection } from "./ExecutionPlan";
import { InlineExecutionDetails } from "./InlineExecutionDetails";
import { InlineTaskDescription } from "./InlineTaskDescription";
import { Relations } from "./OverviewRelations";
import { TaskControlSection } from "./TaskControlSection";
import { TaskDeliverables, TaskRelatedResources } from "./TaskDeliverables";
import { useTaskDeliverables } from "./useTaskDeliverables";
import "./execution-feedback.css";

export interface UnifiedTaskPanelProps {
  readonly task: TaskRecord;
  readonly hubConnected?: boolean;
  readonly activityClient?: HubClient | null;
  readonly clientRef?: RefObject<HubClient | null>;
  readonly activityHint?: ActivityHint | null;
  readonly progressSummary: ProgressSummary | null;
  readonly tree: TaskTreeResponse | null;
  readonly onOpenReport: (markdown: string, recordedAtMs: number | null) => void;
  readonly onOpenDetails?: () => void;
  readonly onCopyText?: (label: string, text: string) => void;
  readonly onSelectTask?: (taskId: string) => void;
  readonly taskLabels?: ReadonlyMap<string, string>;
  readonly workerOnline?: ReadonlyMap<string, boolean>;
  readonly workerRecords?: readonly WorkerRecord[];
  readonly onOpenWorker?: (workerId: string) => void;
  readonly onExploreRelations?: (taskId: string) => void;
  readonly refreshing?: boolean;
  readonly detailsTriggerRef?: RefObject<HTMLButtonElement | null>;
}

function StatusContextNote({
  task,
  online,
}: {
  readonly task: TaskRecord;
  readonly online: boolean | undefined;
}) {
  const cancelLabels = {
    uncertain: "Result unconfirmed",
    failed: "Cancel request failed",
    confirmed: "Cancel confirmed",
    unsupported: "Executor does not support cancel",
  } as const;

  const isWarn = task.cancelState === "failed" || task.cancelState === "uncertain";
  const note = task.cancelState
    ? cancelLabels[task.cancelState]
    : online === false && task.claimedWorkerId && task.status === "dispatched"
      ? "Worker offline · last observed"
      : task.status === "queued"
        ? "Waiting for a Worker to claim"
        : task.status === "held"
          ? "Waiting for prerequisites"
          : null;

  if (note === null && !(task.status === "cancelled" && task.cancelReason)) {
    return null;
  }

  return (
    <div className="exec-summary" aria-label="Execution Summary">
      {note !== null ? (
        <span className="exec-summary-status" data-tone={isWarn ? "warn" : "neutral"}>
          {note}
        </span>
      ) : null}
      {task.status === "cancelled" && task.cancelReason ? (
        <p className="exec-summary-note">{task.cancelReason}</p>
      ) : null}
    </div>
  );
}

/** One-shot tab restore used only when returning from the Markdown report popup. */
let pendingReportReturnTab: { taskId: string; tab: "overview" | "activity" } | null = null;

export function UnifiedTaskPanel({
  task,
  hubConnected = true,
  activityHint = null,
  activityClient = null,
  clientRef,
  progressSummary,
  tree,
  onOpenReport,
  onCopyText = () => undefined,
  onSelectTask,
  taskLabels,
  workerOnline,
  workerRecords = [],
  detailsTriggerRef,
  onExploreRelations,
}: UnifiedTaskPanelProps) {
  const fallbackClientRef = useRef<HubClient | null>(activityClient);
  fallbackClientRef.current = activityClient;
  const effectiveClientRef = clientRef ?? fallbackClientRef;

  const [activeTab, setActiveTab] = useState<"overview" | "activity">(() => {
    if (pendingReportReturnTab?.taskId === task.id) {
      const restored = pendingReportReturnTab.tab;
      pendingReportReturnTab = null;
      return restored;
    }
    pendingReportReturnTab = null;
    return "overview";
  });

  useEffect(() => {
    if (pendingReportReturnTab?.taskId === task.id) {
      const restored = pendingReportReturnTab.tab;
      pendingReportReturnTab = null;
      setActiveTab(restored);
      return;
    }
    setActiveTab("overview");
  }, [task.id]);

  const handleOpenReport = useCallback(
    (markdown: string, recordedAtMs: number | null) => {
      pendingReportReturnTab = { taskId: task.id, tab: activeTab };
      onOpenReport(markdown, recordedAtMs);
    },
    [activeTab, onOpenReport, task.id],
  );

  const worker =
    task.claimedWorkerId === null
      ? null
      : (workerRecords.find((item) => item.workerId === task.claimedWorkerId) ?? null);
  const online =
    task.claimedWorkerId === null
      ? undefined
      : (workerOnline?.get(task.claimedWorkerId) ??
        (worker === null ? undefined : isWorkerOnline(worker)));

  const running = task.status === "dispatched" && task.run?.endedAtMs == null;
  const live = running && task.run?.startedAtMs != null && !task.cancelState && hubConnected && online !== false;

  const downloadArtifact = useCallback(
    (artifact: ArtifactMetadata) => {
      const client = effectiveClientRef.current;
      if (client === null) return;
      void client
        .getTaskArtifact(task.id, artifact.id)
        .then((blob) => {
          const url = URL.createObjectURL(blob);
          const anchor = document.createElement("a");
          anchor.href = url;
          anchor.download = artifact.name;
          document.body.appendChild(anchor);
          anchor.click();
          anchor.remove();
          URL.revokeObjectURL(url);
        })
        .catch(() => undefined);
    },
    [effectiveClientRef, task.id],
  );

  /* Parse deliverables once here, not in both children, and off the initial
     bundle: the Markdown extractor is loaded on demand. */
  const deliverables = useTaskDeliverables(task);
  const deliverablesSection = (
    <TaskDeliverables
      task={task}
      outputs={deliverables.outputs}
      loaded={deliverables.loaded}
      onOpenReport={handleOpenReport}
      onDownloadArtifact={downloadArtifact}
    />
  );
  const planSection = (
    <PlanSection
      key={`${task.id}:${task.status}`}
      status={task.status}
      steps={task.progress}
      summary={progressSummary}
      live={running && hubConnected && online !== false}
    />
  );
  const isTerminal = task.status === "finished" || task.status === "cancelled";
  const hasAnyDeliverable =
    Boolean(task.deliverable.summary?.trim()) ||
    Boolean(task.deliverable.result?.markdown?.trim()) ||
    task.deliverable.artifacts.length > 0 ||
    deliverables.outputs.length > 0;
  const deliverablesFirst = isTerminal || hasAnyDeliverable;

  return (
    <div className="unified-task-panel" data-task-status={task.status}>
      <div className="task-detail-tabs" role="tablist" aria-label="Task detail sections">
        <button
          type="button"
          role="tab"
          className="task-detail-tab"
          aria-selected={activeTab === "overview"}
          data-active={activeTab === "overview" ? "true" : undefined}
          onClick={() => setActiveTab("overview")}
        >
          <span>Overview</span>
        </button>
        <button
          ref={detailsTriggerRef}
          type="button"
          role="tab"
          className="task-detail-tab"
          aria-selected={activeTab === "activity"}
          data-active={activeTab === "activity" ? "true" : undefined}
          onClick={() => setActiveTab("activity")}
        >
          <span>Activity</span>
          {live && task.activityCount > 0 ? (
            <span className="recent-live-dot" aria-hidden="true" />
          ) : null}
          <span className="task-detail-tab-count tabular">{task.activityCount}</span>
        </button>
      </div>

      {activeTab === "overview" ? (
        <>
          <StatusContextNote task={task} online={online} />

          <TaskControlSection
            task={task}
            clientRef={effectiveClientRef}
            active={hubConnected}
          />

          {deliverablesFirst ? deliverablesSection : planSection}
          {deliverablesFirst ? planSection : deliverablesSection}

          <InlineTaskDescription prompt={task.task.prompt} onCopyText={onCopyText} />
          <TaskRelatedResources related={deliverables.related} />

          {task.blockedBy.length > 0 && onExploreRelations ? (
            <button
              className="task-section-link"
              type="button"
              onClick={() => onExploreRelations(task.id)}
            >
              View dependencies
            </button>
          ) : null}

          <Relations
            task={task}
            tree={tree}
            taskLabels={taskLabels}
            onSelectTask={onSelectTask}
          />
        </>
      ) : (
        <InlineExecutionDetails
          task={task}
          clientRef={effectiveClientRef}
          activityHint={activityHint}
          expanded={activeTab === "activity"}
          onToggleExpanded={() => setActiveTab("overview")}
          standalone
          onOpenReport={handleOpenReport}
          onCopyText={onCopyText}
        />
      )}
    </div>
  );
}
