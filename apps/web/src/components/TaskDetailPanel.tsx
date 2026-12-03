/** Read-only Task inspector, report reader launch and on-demand diagnostics. */
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { RefObject } from "react";
import { ArrowLeft, ArrowUpRight, Inbox, RotateCcw } from "lucide-react";

import type { HubClient } from "../api/client";
import type { SnapshotTaskSummary, TaskRecord, TaskTreeResponse, WorkerRecord } from "../api/types";
import { formatRelativeTime } from "../format";
import { workerSlots } from "../model/workerInventory";
import { isWorkerOnline, workerLabel } from "../model/workerPresence";
import type { ActivityHint } from "../state/useTaskActivity";
import { useActivityAutoRead, useTaskActivity } from "../state/useTaskActivity";
import type { TaskReportView } from "./TaskReportPane";
import { DetailErrorNotice } from "./taskDetail/DetailErrorNotice";
import {
  LoadedDetailHeader,
  PendingDetailHeader,
} from "./taskDetail/DetailHeader";
import { ActivityTabView } from "./taskDetail/ActivityTabView";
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
        返回任务
      </button>
      <div className="worker-quick-identity">
        <div>
          <span className="workspace-context-kicker">WORKER</span>
          <h3>{workerLabel(worker) || worker.workerId}</h3>
        </div>
        <span className="worker-quick-presence" data-online={online ? "true" : "false"}>
          {online ? "在线" : "离线"}
        </span>
      </div>
      <dl className="worker-quick-facts">
        <div>
          <dt>本任务槽位</dt>
          <dd className="mono">{task.slotId ?? "—"}</dd>
        </div>
        <div>
          <dt>最后联系</dt>
          <dd>{formatRelativeTime(worker.lastSeenAtMs)}</dd>
        </div>
        <div>
          <dt>报告容量</dt>
          <dd>{workerSlots(worker)} Slots</dd>
        </div>
        <div>
          <dt>任务要求能力</dt>
          <dd>
            {required.length === 0 ? (
              <span className="muted">未记录</span>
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
        查看该 Worker 的全部任务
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
  readonly activityHint?: ActivityHint | null;
  /** Display titles keyed by Task id from the loaded Snapshot. */
  readonly taskLabels?: ReadonlyMap<string, string>;
  /** Current Worker presence keyed by Worker id. */
  readonly workerOnline?: ReadonlyMap<string, boolean>;
  readonly workers?: readonly WorkerRecord[];
  /** Opens the Workers surface focused on a Worker. */
  readonly onOpenWorker?: (workerId: string) => void;
  readonly onExploreRelations?: (taskId: string) => void;
  readonly onLocateInList?: (taskId: string) => void;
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
    taskLabels,
    workerOnline,
    workers = [],
    onOpenWorker,
    onExploreRelations,
    onLocateInList,
    expanded = false,
    onToggleExpanded,
    restoreScrollTop,
    onScrollPositionChange,
  } = props;

  const [jsonMode, setJsonMode] = useState(false);
  const [detailsOpen, setDetailsOpen] = useState(false);
  const detailsBackRef = useRef<HTMLButtonElement | null>(null);
  const detailsTriggerRef = useRef<HTMLButtonElement | null>(null);
  const mainScrollRef = useRef(0);
  const [workerQuickId, setWorkerQuickId] = useState<string | null>(null);
  const [showPendingSkeleton, setShowPendingSkeleton] = useState(false);
  const detailBodyRef = useRef<HTMLDivElement | null>(null);

  const selectionId = selectedTaskId ?? task?.id ?? null;

  // A new Task selection starts at the top, not the raw JSON or a prior
  // worker drill-down.
  useEffect(() => {
    setJsonMode(false);
    setDetailsOpen(false);
    setWorkerQuickId(null);
    mainScrollRef.current = 0;
  }, [selectionId]);

  useEffect(() => {
    if (!detailsOpen) return;
    const frame = window.requestAnimationFrame(() => detailsBackRef.current?.focus());
    return () => window.cancelAnimationFrame(frame);
  }, [detailsOpen]);

  useLayoutEffect(() => {
    if (detailBodyRef.current !== null) {
      detailBodyRef.current.scrollTop =
        restoreScrollTop ?? mainScrollRef.current;
    }
  }, [restoreScrollTop, selectionId]);

  useEffect(() => {
    if (!loading || task !== null) {
      setShowPendingSkeleton(false);
      return;
    }
    const timer = window.setTimeout(() => setShowPendingSkeleton(true), 200);
    return () => window.clearTimeout(timer);
  }, [loading, task]);

  const activityVisible = task !== null && detailsOpen && !jsonMode;
  const activity = useTaskActivity({ taskId: selectionId, clientRef });
  useActivityAutoRead(activity, {
    taskId: selectionId,
    activityCount: task?.activityCount ?? 0,
    active: activityVisible,
    hint: activityHint,
  });

  const openReport = (markdown: string, recordedAtMs: number | null): void => {
    onOpenReport({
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
          title={summary?.title || summary?.id || selectionId}
          status={summary?.status ?? null}
          taskId={selectionId}
          loading={false}
          onClose={onClose}
        />
        <div className="detail-body">
          {error === null ? (
            loading ? (
              showPendingSkeleton ? (
                <div className="inspector-pending-skeleton" role="status" aria-label="Loading Task">
                  <span className="inspector-skeleton-line" data-width="short" />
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
                <span className="visually-hidden" role="status">
                  Loading Task…
                </span>
              )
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

  const header = (
      <LoadedDetailHeader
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
        onToggleExpanded={onToggleExpanded ?? (() => undefined)}
        returnTask={returnTask}
        onReturnTask={onReturnTask}
        onLocateInList={onLocateInList}
      />
  );

  if (jsonMode) {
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

  if (detailsOpen) {
    return (
      <aside className="detail-pane" aria-label="Task execution details">
        {header}
        <div className="detail-body task-details-view">
          <button
            ref={detailsBackRef}
            type="button"
            className="task-details-back"
            onClick={() => {
              setDetailsOpen(false);
              window.requestAnimationFrame(() => {
                detailsTriggerRef.current?.focus();
                if (detailBodyRef.current !== null) {
                  detailBodyRef.current.scrollTop = mainScrollRef.current;
                }
              });
            }}
          >
            ← 返回任务
          </button>
          {error === null ? null : (
            <DetailErrorNotice
              message={error}
              busy={loading}
              onRetry={onRetry}
              onDismiss={onDismissError}
            />
          )}
          <ActivityTabView
            task={task}
            activity={activity}
            onCopyText={onCopyText}
          />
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

  return (
    <aside className="detail-pane" aria-label="Task detail">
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
          task={task}
          progressSummary={summary?.id === task.id ? summary.progressSummary : null}
          tree={tree}
          onCopyText={onCopyText}
          onOpenReport={openReport}
          onOpenDetails={() => setDetailsOpen(true)}
          onOpenWorker={setWorkerQuickId}
          onExploreRelations={onExploreRelations}
          onSelectTask={onSelectTask}
          taskLabels={taskLabels}
          workerOnline={workerOnline}
          workerRecords={workers}
          refreshing={loading}
          detailsTriggerRef={detailsTriggerRef}
        />
      </div>
    </aside>
  );
}
