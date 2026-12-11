/**
 * The Task inspector's primary surface.
 *
 * Narrow mode shows two tabs, Overview | Activity, with Overview active by
 * default. `overviewOnly` hides the tab row and renders Overview alone — the
 * expanded workbench can then place Result & Artifacts as a standalone module
 * beside it.
 *
 * Overview is lifecycle-first: a status observation (including a failed native
 * Harness turn, a queued capability mismatch, and clickable held blockers),
 * then the execution plan, then Result & Artifacts, the Task instructions,
 * dependencies, and collapsed routing metadata. The Web UI never mutates a
 * Task and never offers lifecycle commands.
 */

import { useId, useMemo, useRef, useState } from "react";
import type { KeyboardEvent as ReactKeyboardEvent, RefObject } from "react";
import { ChevronRight } from "lucide-react";

import type { HubClient } from "../../api/client";
import type { ProgressSummary, SnapshotTaskSummary, TaskRecord, TaskTreeResponse, WorkerRecord } from "../../api/types";
import { EXECUTOR_KIND_LABELS, formatRelativeTime, TASK_STATUS_META } from "../../format";
import { shortId } from "../../model/shortId";
import { isWorkerOnline, workerLabel } from "../../model/workerPresence";
import {
  selectTaskPresentation,
} from "../../model/taskPresentation";
import type { ActivityHint } from "../../state/useTaskActivity";
import { PlanSection } from "./ExecutionPlan";
import { InlineExecutionDetails } from "./InlineExecutionDetails";
import { InlineTaskDescription } from "./InlineTaskDescription";
import { Relations } from "./OverviewRelations";
import { ResultAndArtifacts, TaskRelatedResources } from "./ResultAndArtifacts";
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
  readonly onOpenReport: (markdown: string, recordedAtMs: number | null, source?: "summary") => void;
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
  /** Hide the tab row and render Overview alone (expanded workbench). */
  readonly overviewOnly?: boolean;
  readonly tab?: "overview" | "activity";
  readonly onTabChange?: (tab: "overview" | "activity") => void;
  /**
   * Leave Result & Artifacts out of Overview so a caller can render the shared
   * module separately (the expanded workbench's Result column). Defaults to
   * `false`; the narrow Overview always embeds it.
   */
  readonly omitResultArtifacts?: boolean;
}

function isTerminalStatus(status: TaskRecord["status"]): boolean {
  return status === "finished" || status === "cancelled";
}

function isPreRunStatus(status: TaskRecord["status"]): boolean {
  return status === "draft" || status === "queued" || status === "held";
}

function StatusContextNote({
  task,
  online,
  workers,
  onSelectTask,
}: {
  readonly task: TaskRecord;
  readonly online: boolean | undefined;
  readonly onSelectTask?: (taskId: string) => void;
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
        : null;

  const endOutcome = task.run?.endOutcome ?? null;
  const endOutcomeNote =
    endOutcome === "failed"
      ? "Last Harness turn failed · Task status unchanged"
      : endOutcome === "interrupted"
        ? "Last Harness turn was interrupted · Task status unchanged"
        : null;

  const isArchived = task.archivedAtMs != null && Number.isFinite(task.archivedAtMs);
  /* Held blockers are stated once, here as clickable upstream Tasks; the
     Relations section omits the same upstream rows instead of repeating them.
     Downstream stays visible even when it shares an ID with a blocker. */
  const heldBlockers = task.status === "held" ? task.blockedBy : [];

  const hasBanner =
    task.status === "draft" || task.status === "queued" || task.status === "held";

  if (
    note === null &&
    endOutcomeNote === null &&
    heldBlockers.length === 0 &&
    !hasBanner &&
    !(task.status === "cancelled" && task.cancelReason) &&
    !isArchived
  ) {
    return null;
  }

  const bannerText =
    task.status === "draft"
      ? "Not released for execution"
      : task.status === "queued"
        ? signal.text
        : null;
  const bannerTone = signal.tone === "missing-capability" ? "warn" : "neutral";

  return (
    <div className="exec-summary" aria-label="Execution Summary">
      {bannerText !== null ? (
        <div className="status-banner" data-banner={task.status} data-tone={bannerTone}>
          <span className="status-banner-label">
            {task.status === "draft" ? "Draft" : "Queued"}
          </span>
          <span className="status-banner-text">{bannerText}</span>
        </div>
      ) : null}
      {task.status === "held" ? (
        <div className="status-banner" data-banner="held" data-tone="neutral">
          <span className="status-banner-label">Held</span>
          <span className="status-banner-text">
            <span className="status-banner-blockers-label">
              {heldBlockers.length > 0 ? "Blocked by" : signal.text}
            </span>
            {heldBlockers.length > 0 ? (
              <span className="status-banner-blockers">
                {heldBlockers.map((dep, index) => {
                  const label = `${shortId(dep.taskId)} (${TASK_STATUS_META[dep.status].label})`;
                  return (
                    <span key={dep.taskId}>
                      {index > 0 ? ", " : " "}
                      {onSelectTask ? (
                        <button
                          type="button"
                          className="status-banner-blocker"
                          title={dep.taskId}
                          onClick={() => onSelectTask(dep.taskId)}
                        >
                          {label}
                        </button>
                      ) : (
                        <span className="status-banner-blocker" title={dep.taskId}>{label}</span>
                      )}
                    </span>
                  );
                })}
              </span>
            ) : null}
          </span>
        </div>
      ) : null}
      {endOutcomeNote !== null ? (
        <span className="exec-summary-status" data-tone="warn">
          {endOutcomeNote}
        </span>
      ) : null}
      {note !== null ? (
        <span className="exec-summary-status" data-tone={isWarn ? "warn" : "neutral"}>
          {note}
        </span>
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
  if (!claimant && (!hasAny || isTerminalStatus(task.status))) {
    return null;
  }

  const preferredWorker =
    preferredWorkerId === null
      ? null
      : (workerRecords.find((item) => item.workerId === preferredWorkerId) ?? null);

  return (
    <details className="overview-routing">
      <summary className="inline-task-desc-summary">
        <ChevronRight size={13} className="inline-task-desc-chevron" aria-hidden="true" />
        <span className="inline-task-desc-title">Routing</span>
        <span className="inline-task-desc-preview tabular">
          {claimant && claimedWorker ? workerLabel(claimedWorker) : "Requirements & preferences"}
        </span>
      </summary>
      <dl className="task-routing-list">
        {claimant && <div className="task-routing-row">
          <dt>Claimed worker</dt>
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
            <dt>Preferred worker</dt>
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
    </details>
  );
}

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
  overviewOnly = false,
  tab, onTabChange,
  omitResultArtifacts = false,
}: UnifiedTaskPanelProps) {
  const fallbackClientRef = useRef<HubClient | null>(activityClient);
  fallbackClientRef.current = activityClient;
  const effectiveClientRef = clientRef ?? fallbackClientRef;

  const [localTab, setLocalTab] = useState<"overview" | "activity">("overview");
  const activeTab = tab ?? localTab;
  const setActiveTab = onTabChange ?? setLocalTab;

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

  /* Parse deliverables once here, not in both children, and off the initial
     bundle: the Markdown extractor is loaded on demand. */
  const deliverables = useTaskDeliverables(task);
  const showPlan = !(
    isPreRunStatus(task.status) &&
    (task.progress === null || task.progress.length === 0)
  );
  const planSection = showPlan ? (
    <PlanSection
      key={`${task.id}:${task.status}`}
      status={task.status}
      steps={task.progress}
      summary={progressSummary}
      live={running && hubConnected && online !== false}
    />
  ) : null;

  /* Held blockers are rendered once, as clickable upstream Tasks in the
     status banner. Relations must not repeat those same upstream rows, but a
     downstream Task keeps its row even when it shares an ID. */
  const blockerIds = useMemo(
    () => new Set(task.status === "held" ? task.blockedBy.map((dep) => dep.taskId) : []),
    [task.status, task.blockedBy],
  );

  const tabBaseId = useId();
  const overviewTabId = `${tabBaseId}-tab-overview`;
  const activityTabId = `${tabBaseId}-tab-activity`;
  const overviewPanelId = `${tabBaseId}-panel-overview`;
  const activityPanelId = `${tabBaseId}-panel-activity`;
  const overviewTabRef = useRef<HTMLButtonElement | null>(null);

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
    const nextTab =
      event.key === "Home"
        ? "overview"
        : event.key === "End"
          ? "activity"
          : activeTab === "overview"
            ? "activity"
            : "overview";
    setActiveTab(nextTab);
    if (nextTab === "overview") {
      overviewTabRef.current?.focus();
    } else {
      detailsTriggerRef?.current?.focus();
    }
  };


  const overview = (
    <div
      id={overviewOnly ? undefined : overviewPanelId}
      role={overviewOnly ? undefined : "tabpanel"}
      aria-labelledby={overviewOnly ? undefined : overviewTabId}
      className="task-detail-tabpanel task-detail-overview-panel"
    >
      <StatusContextNote
        task={task}
        online={online}
        workers={workerRecords}
        onSelectTask={onSelectTask}
      />

      {omitResultArtifacts ? null : (
        <ResultAndArtifacts
          task={task}
          outputs={deliverables.outputs}
          clientRef={effectiveClientRef}
          onOpenReport={onOpenReport}
          onCopyText={onCopyText}
        />
      )}

      {planSection}
      <InlineTaskDescription prompt={task.task.prompt} onCopyText={onCopyText} />
      <TaskRelatedResources related={deliverables.related} />

      {task.status !== "held" && task.blockedBy.length > 0 && onExploreRelations ? (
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
        excludeTaskIds={blockerIds}
        onSelectTask={onSelectTask}
      />

      <RoutingFacts task={task} workerRecords={workerRecords} onOpenWorker={onOpenWorker} />
    </div>
  );

  if (overviewOnly) {
    return (
      <div className="unified-task-panel" data-task-status={task.status} data-overview-only="true">
        {overview}
      </div>
    );
  }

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
          {task.activityCount > 0 ? (
            <span className="task-detail-tab-count tabular">{task.activityCount}</span>
          ) : null}
        </button>
      </div>

      {activeTab === "overview" ? overview : (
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
            onOpenReport={onOpenReport}
            onCopyText={onCopyText}
          />
        </div>
      )}
    </div>
  );
}
