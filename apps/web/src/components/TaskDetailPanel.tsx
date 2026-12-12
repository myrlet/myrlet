/** Read-only Task inspector, report reader launch and on-demand diagnostics. */
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { RefObject } from "react";
import { ArrowLeft, ArrowUpRight, Inbox, RotateCcw } from "lucide-react";

import type { HubClient } from "../api/client";
import type { SnapshotTaskSummary, TaskRecord, TaskTreeResponse, WorkerRecord } from "../api/types";
import { formatRelativeTime } from "../format";
import { hasResultMarkdown } from "../model/taskResult";
import { workerSlots } from "../model/workerInventory";
import { isWorkerOnline, workerLabel } from "../model/workerPresence";
import type { ActivityHint } from "../state/useTaskActivity";
import type { TaskReportView } from "./TaskReportPane";
import { DetailErrorNotice } from "./taskDetail/DetailErrorNotice";
import {
  LoadedDetailHeader,
  PendingDetailHeader,
} from "./taskDetail/DetailHeader";
import { ExpandedTaskReading, type ReadingMode } from "./taskDetail/ExpandedTaskReading";
import { JsonViewer } from "./taskDetail/JsonViewer";
import { UnifiedTaskPanel } from "./taskDetail/UnifiedTaskPanel";


function WorkerQuickView({
  worker,
  task,
  onBack,
  onOpenAll,
}: {
  readonly worker: WorkerRecord;
  readonly task: TaskRecord;
  readonly onBack: () => void;
  readonly onOpenAll: () => void;
}) {
  const online = isWorkerOnline(worker);
  const required = task.task.routing.requiredCapabilities ?? [];
  return (
    <div className="worker-quick-view">
      <button type="button" className="worker-quick-back" onClick={onBack}>
        <ArrowLeft size={13} strokeWidth={1.75} aria-hidden="true" />
        Back to Tasks
      </button>
      <div className="worker-quick-identity">
        <div>
          <span className="workspace-context-kicker">WORKER</span>
          <h3>{workerLabel(worker) || worker.workerId}</h3>
        </div>
        <span className="worker-quick-presence" data-online={online ? "true" : "false"}>
          {online ? "Online" : "Offline"}
        </span>
      </div>
      <dl className="worker-quick-facts">
        <div>
          <dt>Capacity</dt>
          <dd className="tabular">
            {online
              ? `Running ${worker.activeTasks} / ${workerSlots(worker)}`
              : `Last reported ${workerSlots(worker)}`}
          </dd>
        </div>
        <div>
          <dt>Last seen</dt>
          <dd>{formatRelativeTime(worker.lastSeenAtMs)}</dd>
        </div>
        <div>
          <dt>Required capabilities</dt>
          <dd>
            {required.length === 0 ? (
              <span className="muted">Not recorded</span>
            ) : (
              <span className="worker-quick-caps">
                {required.map((capability) => (
                  <span key={capability} className="capability-chip">
                    {capability}
                  </span>
                ))}
              </span>
            )}
          </dd>
        </div>
      </dl>
      <button type="button" className="button button-sm button-primary" onClick={onOpenAll}>
        View all Tasks for this Worker
        <ArrowUpRight size={13} strokeWidth={1.75} aria-hidden="true" />
      </button>
    </div>
  );
}

export interface TaskDetailPanelProps {
  readonly selectedTaskId: string | null;
  readonly summary: SnapshotTaskSummary | null;
  readonly task: TaskRecord | null;
  readonly tree: TaskTreeResponse | null;
  readonly loading: boolean;
  readonly error: string | null;
  readonly onClose: () => void;
  readonly onSelectTask: (taskId: string) => void;
  readonly onCopyText: (label: string, text: string) => void;
  /** Re-read the current selection without dropping what is already shown. */
  readonly onRetry: () => void;
  /** Dismiss the failure notice and keep the panel open. */
  readonly onDismissError: () => void;
  /** The live Hub session client, so the reference column can page Activity. */
  readonly clientRef: RefObject<HubClient | null>;
  /** Opens a report in the workspace's main reading column. */
  readonly onOpenReport: (report: TaskReportView) => void;
  readonly returnTask?: { readonly id: string; readonly title: string } | null;
  readonly onReturnTask?: () => void;
  /** Latest `task.activity` hint from the Hub session, if any. */
  readonly hubConnected?: boolean;
  readonly activityHint?: ActivityHint | null;
  /** Display titles keyed by Task id from the loaded Snapshot. */
  readonly taskLabels?: ReadonlyMap<string, string>;
  /** Current Worker presence keyed by Worker id. */
  readonly workerOnline?: ReadonlyMap<string, boolean>;
  readonly workers?: readonly WorkerRecord[];
  /** Opens the Workers surface focused on a Worker. */
  readonly onInspectWorkers?: () => void;
  readonly onOpenWorker?: (workerId: string) => void;
  readonly onExploreRelations?: (taskId: string) => void;
  readonly onLocateInList?: (taskId: string) => void;
  /** Loaded Snapshot summaries; relations also index these dependency facts. */
  readonly fromHistory?: boolean;
  readonly snapshotTasks?: readonly SnapshotTaskSummary[];
  /** The Snapshot page is bounded and may omit an older related Task. */
  readonly snapshotTruncated?: boolean;
  /** Workbench mode: render the unified Task workspace wider. */
  readonly expanded?: boolean;
  /** Toggles workbench mode; the header's `⤢` button calls it. */
  readonly onToggleExpanded?: () => void;
  readonly restoreScrollTop?: number;
  readonly onScrollPositionChange?: (scrollTop: number) => void;
}

export function TaskDetailPanel(props: TaskDetailPanelProps) {
  const {
    selectedTaskId,
    summary,
    task,
    tree,
    loading,
    error,
    onClose,
    onSelectTask,
    onCopyText,
    onRetry,
    onDismissError,
    clientRef,
    onOpenReport,
    returnTask = null,
    onReturnTask,
    activityHint = null,
    hubConnected = true,
    taskLabels,
    workerOnline,
    workers = [],
    onOpenWorker,
    onExploreRelations,
    onLocateInList,
    snapshotTasks = [],
    snapshotTruncated = false,
    expanded = false,
    onToggleExpanded,
    restoreScrollTop,
    onScrollPositionChange,
  } = props;

  const [tab, setTab] = useState<"overview" | "activity">("overview");
  const [readingMode, setReadingMode] = useState<ReadingMode>("Activity");
  const [jsonMode, setJsonMode] = useState(false);
  const detailsTriggerRef = useRef<HTMLButtonElement | null>(null);
  const mainScrollRef = useRef(0);
  const [workerQuickId, setWorkerQuickId] = useState<string | null>(null);
  const detailBodyRef = useRef<HTMLDivElement | null>(null);

  const selectionId = selectedTaskId ?? task?.id ?? null;

  // A new Task selection starts at the top, not the raw JSON or a prior
  // worker drill-down.
  useEffect(() => {
    setJsonMode(false);
    setReadingMode("Activity");
    setTab("overview");
    setWorkerQuickId(null);
    mainScrollRef.current = 0;
  }, [selectionId]);

  useLayoutEffect(() => {
    if (detailBodyRef.current !== null) {
      detailBodyRef.current.scrollTop =
        restoreScrollTop ?? mainScrollRef.current;
    }
  }, [restoreScrollTop, selectionId]);

  const openReport = (markdown: string, recordedAtMs: number | null, source?: "summary"): void => {
    onOpenReport({
      source,
      taskId: task?.id ?? selectionId ?? "",
      title: task?.task.title ?? summary?.title ?? "Task report",
      markdown,
      recordedAtMs,
      scrollTop: detailBodyRef.current?.scrollTop ?? 0,
    });
  };

  if (selectionId === null) {
    return (
      <aside className="detail-pane" aria-label="Task detail">
        <div className="pane-empty">
          <Inbox size={20} aria-hidden="true" />
          <span className="pane-empty-title">No Task selected</span>
          <span>Select a Task to inspect its Overview and Activity.</span>
        </div>
      </aside>
    );
  }

  if (task === null) {
    // Snapshot facts are enough to keep the header honest while the full read
    // loads or after it failed: the Task never appears to be unselected.
    return (
      <aside className="detail-pane" aria-label="Task detail">
        <PendingDetailHeader
          copyId={() => onCopyText("Task ID", selectionId)}
          historyLabel={props.fromHistory ? (summary?.archivedAtMs != null ? "History · Archived" : "History") : undefined}
          title={summary?.title || summary?.id || selectionId}
          status={summary?.status ?? null}
          taskId={selectionId}
          loading={false}
          onClose={onClose}
          expanded={expanded}
          onToggleExpanded={toggleReader}
        />
        <div className="detail-body">
          {error === null ? (
            loading ? (
              <div
                className="inspector-pending-skeleton task-detail-skeleton"
                role="status"
                aria-label="Loading Task"
              >
                {/* The loaded panel opens with its tab row, so the skeleton
                    reserves that exact 34px row and the first content blocks.
                    No eyebrow or title line: the header already shows the real
                    Snapshot title, and the record must not shift it. */}
                <div className="task-detail-skeleton-tabs" aria-hidden="true">
                  <span className="inspector-skeleton-line" data-width="tab" />
                  <span className="inspector-skeleton-line" data-width="tab" />
                  <span className="inspector-skeleton-line" data-width="tab" />
                </div>
                <div className="inspector-source-skeleton">
                  {Array.from({ length: 3 }, (_, index) => (
                    <div key={index}>
                      <span className="inspector-skeleton-line" data-width="label" />
                      <span className="inspector-skeleton-line" />
                    </div>
                  ))}
                </div>
              </div>
            ) : (
              <div className="detail-fallback">
                <p className="detail-empty">Details are not loaded.</p>
                <button type="button" className="button button-sm" onClick={onRetry}>
                  <RotateCcw size={12} aria-hidden="true" />
                  <span>Load Task</span>
                </button>
              </div>
            )
          ) : (
            <DetailErrorNotice
              message={error}
              busy={loading}
              onRetry={onRetry}
              onDismiss={onDismissError}
            />
          )}
        </div>
      </aside>
    );
  }

  function toggleReader() {
    if (!expanded && task) {
      const { result, summary, artifacts, links } = task.deliverable;
      const hasOutput = hasResultMarkdown(result?.markdown) || summary?.trim() || artifacts.length || links.length;
      setReadingMode(jsonMode ? "JSON" : tab === "overview" && task.status === "finished" && hasOutput
        ? "Result & Artifacts" : "Activity");
    }
    onToggleExpanded?.();
  }

  const header = (
      <LoadedDetailHeader
        historyLabel={props.fromHistory ? (task.archivedAtMs != null ? "History · Archived" : "History") : undefined}
        task={task}
        tree={tree}
        loading={loading}
        copyId={() => onCopyText("Task ID", task.id)}
        onCopyText={onCopyText}
        onSelectTask={onSelectTask}
        onClose={onClose}
        jsonMode={jsonMode}
        onToggleJson={() => setJsonMode(!jsonMode)}
        expanded={expanded}
        onToggleExpanded={toggleReader}
        returnTask={returnTask}
        onReturnTask={onReturnTask}
        onLocateInList={onLocateInList}
        workers={workers}
        workerOnline={workerOnline}
      />
  );

  if (jsonMode && !expanded) {
    return (
      <aside className="detail-pane" aria-label="Task detail">
        {header}
        <div className="detail-body">
          {error === null ? null : (
            <DetailErrorNotice
              message={error}
              busy={loading}
              onRetry={onRetry}
              onDismiss={onDismissError}
            />
          )}
          <JsonViewer value={task} onCopyText={onCopyText} />
        </div>
      </aside>
    );
  }

  const quickWorker =
    workerQuickId === null
      ? null
      : workers.find((worker) => worker.workerId === workerQuickId) ?? null;
  if (quickWorker !== null) {
    return (
      <aside className="detail-pane" aria-label="Task detail">
        {header}
        <WorkerQuickView
          worker={quickWorker}
          task={task}
          onBack={() => setWorkerQuickId(null)}
          onOpenAll={() => {
            setWorkerQuickId(null);
            onOpenWorker?.(quickWorker.workerId);
          }}
        />
      </aside>
    );
  }

  const context = (
    <>
      {header}

      <div
        ref={detailBodyRef}
        className={expanded ? "detail-body detail-body-workbench" : "detail-body"}
        onScroll={(event) => {
          mainScrollRef.current = event.currentTarget.scrollTop;
          onScrollPositionChange?.(event.currentTarget.scrollTop);
        }}
      >
        {error === null ? null : (
          <DetailErrorNotice
            message={error}
            busy={loading}
            onRetry={onRetry}
            onDismiss={onDismissError}
          />
        )}
        <UnifiedTaskPanel
          tab={tab}
          onTabChange={setTab}
          overviewOnly={expanded}
          omitResultArtifacts={expanded}
          hubConnected={hubConnected}
          activityClient={clientRef.current}
          clientRef={clientRef}
          activityHint={activityHint}
          task={task}
          progressSummary={summary?.id === task.id ? summary.progressSummary : null}
          tree={tree}
          onOpenReport={openReport}
          onCopyText={onCopyText}
          onInspectWorkers={props.onInspectWorkers}
          onOpenWorker={setWorkerQuickId}
          onExploreRelations={onExploreRelations}
          onSelectTask={onSelectTask}
          taskLabels={taskLabels}
          snapshotTasks={snapshotTasks}
          snapshotTruncated={snapshotTruncated}
          relationError={error}
          workerOnline={workerOnline}
          workerRecords={workers}
          refreshing={loading}
          detailsTriggerRef={detailsTriggerRef}
        />
      </div>
    </>
  );
  return <aside className={expanded ? "detail-pane expanded-task-pane" : "detail-pane"} aria-label="Task detail">
    {expanded ? <>
      <section className="workbench-context" aria-label="Task context">{context}</section>
      <ExpandedTaskReading task={task} clientRef={clientRef} activityHint={activityHint} mode={readingMode}
        onMode={setReadingMode} onCopyText={onCopyText} onOpenReport={openReport} />
    </> : context}
  </aside>;
}
