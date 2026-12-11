import { Suspense, lazy, useCallback, useEffect, useId, useRef, useState } from "react";
import type { KeyboardEvent as ReactKeyboardEvent, RefObject } from "react";

import type { HubClient } from "../../api/client";
import type { ArtifactMetadata, ProgressSummary, SnapshotTaskSummary, TaskRecord, TaskTreeResponse, WorkerRecord } from "../../api/types";
import { EXECUTOR_KIND_LABELS, formatRelativeTime, TASK_STATUS_META } from "../../format";
import { shortId } from "../../model/shortId";
import { hasResultMarkdown } from "../../model/taskResult";
import { isWorkerOnline, workerLabel } from "../../model/workerPresence";
import {
  selectTaskPresentation,
  workerMeetsCapabilities,
} from "../../model/taskPresentation";
import type { ActivityHint } from "../../state/useTaskActivity";
import { PlanSection } from "./ExecutionPlan";
import { InlineExecutionDetails } from "./InlineExecutionDetails";
import { InlineTaskDescription } from "./InlineTaskDescription";
import { Relations } from "./OverviewRelations";
import { TaskDeliverables, TaskRelatedResources } from "./TaskDeliverables";
import { useTaskDeliverables } from "./useTaskDeliverables";
import "./execution-feedback.css";

const ResultMarkdown = lazy(() => import("../ResultMarkdown"));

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
  /** Loaded Snapshot summaries, so relations include sibling roots. */
  readonly snapshotTasks?: readonly SnapshotTaskSummary[];
  /** The loaded Snapshot page omits older Tasks that may carry a relation. */
  readonly snapshotTruncated?: boolean;
  /** The last detail read failed; relations may be incomplete. */
  readonly relationError?: string | null;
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
  workers,
}: {
  readonly task: TaskRecord;
  readonly online: boolean | undefined;
  readonly workers: readonly WorkerRecord[];
}) {
  const cancelLabels = {
    uncertain: "Result unconfirmed",
    failed: "Cancel request failed",
    confirmed: "Cancel confirmed",
    unsupported: "Executor does not support cancel",
  } as const;

  /* The shared model owns the queue signal, in its truthful priority: a
     missing capability, a blocked dependency, a Slot wait, then a Worker wait.
     A cancellation answer keeps its own wording so the process outcome is not
     reduced to a generic terminal state. */
  const signal = selectTaskPresentation(task, { workers }).signal;

  const isWarn = task.cancelState === "failed" || task.cancelState === "uncertain";
  const note =
    task.status === "cancelled"
      ? task.cancelState
        ? cancelLabels[task.cancelState]
        : "Cancellation answer not recorded"
      : task.status === "dispatched" && online === false && task.claimedWorkerId
        ? "Worker offline · last observed"
        : task.status === "draft"
          ? signal.text
          : task.status === "held" || task.status === "queued"
            ? signal.ariaText
            : null;

  const heldDetail =
    task.status === "held" && task.blockedBy.length > 0
      ? `Blocked by ${task.blockedBy
          .slice(0, 3)
          .map((dep) => `${shortId(dep.taskId)} (${TASK_STATUS_META[dep.status].label})`)
          .join(", ")}${task.blockedBy.length > 3 ? ` +${task.blockedBy.length - 3} more` : ""}`
      : null;

  const isArchived = task.archivedAtMs != null && Number.isFinite(task.archivedAtMs);

  if (note === null && !(task.status === "cancelled" && task.cancelReason) && !isArchived) {
    return null;
  }

  return (
    <div className="exec-summary" aria-label="Execution Summary">
      {note !== null ? (
        <span className="exec-summary-status" data-tone={isWarn ? "warn" : "neutral"}>
          {note}
        </span>
      ) : null}
      {heldDetail !== null ? <p className="exec-summary-note">{heldDetail}</p> : null}
      {task.status === "draft" ? (
        <p className="exec-summary-note">
          Release via CLI: <code className="mono">myrlet trigger {task.id}</code>
        </p>
      ) : null}
      {task.status === "cancelled" && task.cancelReason ? (
        <p className="exec-summary-note">Reason: {task.cancelReason}</p>
      ) : null}
      {isArchived ? (
        <p
          className="exec-summary-note exec-summary-archived"
          title={`Archived ${new Date(task.archivedAtMs!).toLocaleString()}`}
        >
          Archived {formatRelativeTime(task.archivedAtMs!)} · Hub retains full record; Worker may prune its local directory only after 72h and safety checks; the Hub does not observe that cleanup.
        </p>
      ) : null}
    </div>
  );
}

function RoutingFacts({
  task,
  workerRecords,
  onOpenWorker,
}: {
  readonly onOpenWorker?: (workerId: string) => void;
  readonly task: TaskRecord;
  readonly workerRecords: readonly WorkerRecord[];
}) {
  const claimant = task.claimedWorkerId;
  const claimedWorker = workerRecords.find(worker => worker.workerId === claimant);
  const required = task.task.routing.requiredCapabilities ?? [];
  const preferredWorkerId = task.task.routing.preferredWorkerId ?? null;
  const preferredRole = task.task.routing.preferredRole ?? null;
  const preferredExecutor = task.task.routing.preferredExecutorKind ?? null;
  const preferredModel = task.task.execution.preferredModel ?? null;

  const hasAny =
    required.length > 0 ||
    preferredWorkerId !== null ||
    preferredRole !== null ||
    preferredExecutor !== null ||
    preferredModel !== null;
  if (!claimant && (!hasAny || task.status === "finished" || task.status === "cancelled")) {
    return null;
  }

  const preferredWorker =
    preferredWorkerId === null
      ? null
      : (workerRecords.find((item) => item.workerId === preferredWorkerId) ?? null);
  const noEligibleOnlineWorker =
    task.status === "queued" &&
    required.length > 0 &&
    workerRecords.length > 0 &&
    !workerRecords.some((item) => workerMeetsCapabilities(item, required));

  return (
    <section className="detail-section task-routing-facts" aria-label="Routing requirements">
      <h3 className="detail-section-title">Routing</h3>
      <dl className="task-routing-list">
        {claimant && <div className="task-routing-row">
          <dt>Claimed Worker</dt>
          <dd>{claimedWorker && onOpenWorker ? (
            <button type="button" className="detail-header-worker-btn" onClick={() => onOpenWorker(claimant)}>{workerLabel(claimedWorker)}</button>
          ) : claimedWorker ? workerLabel(claimedWorker) : claimant}</dd>
        </div>}
        {required.length > 0 ? (
          <div className="task-routing-row">
            <dt>Required capabilities</dt>
            <dd className="task-routing-caps">
              {required.map((capability) => (
                <span key={capability} className="capability-chip">
                  {capability}
                </span>
              ))}
            </dd>
          </div>
        ) : null}
        {preferredWorkerId !== null ? (
          <div className="task-routing-row">
            <dt>Preferred Worker</dt>
            <dd className="mono">
              {preferredWorker ? workerLabel(preferredWorker) || preferredWorkerId : preferredWorkerId}
            </dd>
          </div>
        ) : null}
        {preferredRole !== null ? (
          <div className="task-routing-row">
            <dt>Preferred role</dt>
            <dd>{preferredRole}</dd>
          </div>
        ) : null}
        {preferredExecutor !== null ? (
          <div className="task-routing-row">
            <dt>Preferred executor</dt>
            <dd>{EXECUTOR_KIND_LABELS[preferredExecutor]}</dd>
          </div>
        ) : null}
        {preferredModel !== null ? (
          <div className="task-routing-row">
            <dt>Preferred model</dt>
            <dd className="mono">{preferredModel}</dd>
          </div>
        ) : null}
      </dl>
      {noEligibleOnlineWorker ? (
        <p className="task-routing-hint" role="status">
          No online approved Worker currently reports all required capabilities.
        </p>
      ) : null}
    </section>
  );
}

/** One-shot tab restore used only when returning from the Markdown report popup. */
let pendingReportReturnTab: { taskId: string; tab: "result" | "overview" | "activity" } | null = null;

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
  snapshotTasks = [],
  snapshotTruncated = false,
  relationError = null,
  refreshing = false,
  workerOnline,
  workerRecords = [],
  onOpenWorker,
  detailsTriggerRef,
  onExploreRelations,
}: UnifiedTaskPanelProps) {
  const fallbackClientRef = useRef<HubClient | null>(activityClient);
  fallbackClientRef.current = activityClient;
  const effectiveClientRef = clientRef ?? fallbackClientRef;

  const [activeTab, setActiveTab] = useState<"result" | "overview" | "activity">(() => {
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
      signalText={selectTaskPresentation(task, { workers: workerRecords }).signal.text}
    />
  );
  const isTerminal = task.status === "finished" || task.status === "cancelled";
  const hasAnyDeliverable =
    Boolean(task.deliverable.summary?.trim()) ||
    Boolean(task.deliverable.result?.markdown?.trim()) ||
    task.deliverable.artifacts.length > 0 ||
    deliverables.outputs.length > 0;
  const deliverablesFirst = isTerminal || hasAnyDeliverable;

  const tabBaseId = useId();
  const resultTabId = `${tabBaseId}-tab-result`;
  const overviewTabId = `${tabBaseId}-tab-overview`;
  const activityTabId = `${tabBaseId}-tab-activity`;
  const resultPanelId = `${tabBaseId}-panel-result`;
  const overviewPanelId = `${tabBaseId}-panel-overview`;
  const activityPanelId = `${tabBaseId}-panel-activity`;
  const resultTabRef = useRef<HTMLButtonElement | null>(null);
  const overviewTabRef = useRef<HTMLButtonElement | null>(null);

  const hasResult = hasResultMarkdown(task.deliverable.result?.markdown);
  const tabOrder = ["overview", "activity", "result"] as const;

  const handleTabKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (
      event.key !== "ArrowRight" &&
      event.key !== "ArrowLeft" &&
      event.key !== "Home" &&
      event.key !== "End"
    ) {
      return;
    }
    event.preventDefault();
    const currentIndex = tabOrder.indexOf(activeTab);
    const nextTab =
      event.key === "Home"
        ? "overview"
        : event.key === "End"
          ? "result"
          : event.key === "ArrowRight"
            ? tabOrder[(currentIndex + 1) % tabOrder.length]
            : tabOrder[(currentIndex - 1 + tabOrder.length) % tabOrder.length];
    setActiveTab(nextTab);
    if (nextTab === "overview") {
      overviewTabRef.current?.focus();
    } else if (nextTab === "activity") {
      detailsTriggerRef?.current?.focus();
    } else {
      resultTabRef.current?.focus();
    }
  };

  return (
    <div className="unified-task-panel" data-task-status={task.status}>
      <div
        className="task-detail-tabs"
        role="tablist"
        aria-label="Task detail sections"
        onKeyDown={handleTabKeyDown}
      >
        <button
          ref={overviewTabRef}
          id={overviewTabId}
          type="button"
          role="tab"
          className="task-detail-tab"
          aria-selected={activeTab === "overview"}
          aria-controls={overviewPanelId}
          tabIndex={activeTab === "overview" ? 0 : -1}
          data-active={activeTab === "overview" ? "true" : undefined}
          onClick={() => setActiveTab("overview")}
        >
          <span>Overview</span>
        </button>
        <button
          ref={detailsTriggerRef}
          id={activityTabId}
          type="button"
          role="tab"
          className="task-detail-tab"
          aria-selected={activeTab === "activity"}
          aria-controls={activityPanelId}
          tabIndex={activeTab === "activity" ? 0 : -1}
          data-active={activeTab === "activity" ? "true" : undefined}
          onClick={() => setActiveTab("activity")}
        >
          <span>Activity</span>
          {live && task.activityCount > 0 ? (
            <span className="recent-live-dot" aria-hidden="true" />
          ) : null}
          <span className="task-detail-tab-count tabular">{task.activityCount}</span>
        </button>
        <button
          ref={resultTabRef}
          id={resultTabId}
          type="button"
          role="tab"
          className="task-detail-tab"
          aria-selected={activeTab === "result"}
          aria-controls={resultPanelId}
          tabIndex={activeTab === "result" ? 0 : -1}
          data-active={activeTab === "result" ? "true" : undefined}
          onClick={() => setActiveTab("result")}
        >
          <span>Result</span>
          {hasResult ? <span className="task-detail-tab-dot" aria-hidden="true" /> : null}
        </button>
      </div>

      {activeTab === "result" ? (
        <div
          id={resultPanelId}
          role="tabpanel"
          aria-labelledby={resultTabId}
          className="task-detail-tabpanel task-detail-result-panel"
        >
          {hasResult && task.deliverable.result ? (
            <>
              <div className="task-result-tab-bar">
                <span className="task-result-tab-meta">
                  Recorded {formatRelativeTime(task.deliverable.result.recordedAtMs)}
                </span>
                <button
                  type="button"
                  className="task-section-link"
                  onClick={() =>
                    handleOpenReport(
                      task.deliverable.result!.markdown,
                      task.deliverable.result!.recordedAtMs,
                    )
                  }
                >
                  Open full reader
                </button>
              </div>
              <Suspense fallback={<div className="muted">Loading result…</div>}>
                <ResultMarkdown markdown={task.deliverable.result.markdown} />
              </Suspense>
            </>
          ) : (
            <p className="task-result-empty">No result recorded yet.</p>
          )}
        </div>
      ) : activeTab === "overview" ? (
        <div
          id={overviewPanelId}
          role="tabpanel"
          aria-labelledby={overviewTabId}
          className="task-detail-tabpanel task-detail-overview-panel"
        >
          <StatusContextNote task={task} online={online} workers={workerRecords} />
          <RoutingFacts task={task} workerRecords={workerRecords} onOpenWorker={onOpenWorker} />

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
            snapshotTasks={snapshotTasks}
            snapshotTruncated={snapshotTruncated}
            loading={refreshing}
            error={relationError}
            taskLabels={taskLabels}
            onSelectTask={onSelectTask}
          />
        </div>
      ) : (
        <div
          id={activityPanelId}
          role="tabpanel"
          aria-labelledby={activityTabId}
          className="task-detail-tabpanel"
        >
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
        </div>
      )}
    </div>
  );
}
