/**
 * Read-only Task Detail pane with two segmented tabs: Overview and
 * Activity (N). The raw JSON and the workbench's dual-column reading are
 * header toggles, not tabs. Every write entry point (Submit / Finish / Cancel /
 * Subtask / Copy-Retry) belongs to the CLI, not this UI.
 *
 * The panel orchestrates: it owns the active tab, the sliding tab indicator,
 * JSON mode, the Result reader overlay and its focus/scroll restoration, the
 * Activity page lifecycle, the failure notice, and the sticky header. Each tab
 * is a small view with narrow props (`./taskDetail/`), and the ancestry
 * projection is React-free (`./taskDetail/projections`).
 *
 * Facts come from the Hub and the Harness only. `finished` reads "Handling
 * ended", cancellation states such as `uncertain` stay visible, and a missing
 * claim, run record, Progress, or Activity is stated explicitly instead of
 * being guessed.
 */

import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import type { ReactNode, RefObject } from "react";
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
import { OverviewView } from "./taskDetail/OverviewView";
import { ActivityTabView } from "./taskDetail/ActivityTabView";
import { JsonViewer } from "./taskDetail/JsonViewer";

export type DetailTab = "overview" | "activity";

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

/** Exactly two tabs; the count is the Task's captured Activity items. */
function tabEntries(activityCount: number): readonly { id: DetailTab; label: string }[] {
  return [
    { id: "overview", label: "Overview" },
    { id: "activity", label: `Activity (${activityCount})` },
  ];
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
  /** The live Hub session client, so the Activity tab can page its timeline. */
  readonly clientRef: RefObject<HubClient | null>;
  /** Opens a report in the workspace's main reading column. */
  readonly onOpenReport: (report: TaskReportView) => void;
  readonly returnTask?: { readonly id: string; readonly title: string } | null;
  readonly onReturnTask?: () => void;
  /** Dev-only visual preview rendered above the Overview tab content. */
  readonly progressPreview?: ReactNode;
  /** Latest `task.activity` hint from the Hub session, if any. */
  readonly activityHint?: ActivityHint | null;
  /** Display titles keyed by Task id from the loaded Snapshot. */
  readonly taskLabels?: ReadonlyMap<string, string>;
  /** Current Worker presence keyed by Worker id. */
  readonly workerOnline?: ReadonlyMap<string, boolean>;
  readonly workers?: readonly WorkerRecord[];
  /** Opens the Workers surface focused on a Worker. */
  readonly onOpenWorker?: (workerId: string) => void;
  /** Opens the Task in Canvas to explore its relationships. */
  readonly onExploreRelations?: (taskId: string) => void;
  readonly onLocateInList?: (taskId: string) => void;
  /** Workbench mode: hide the tabs and render Activity beside Overview. */
  readonly expanded?: boolean;
  /** Toggles workbench mode; the header's `⤢` button calls it. */
  readonly onToggleExpanded?: () => void;
  readonly activeTab?: DetailTab;
  readonly onTabChange?: (tab: DetailTab) => void;
  readonly restoreScrollTop?: number;
  readonly onScrollPositionChange?: (tab: DetailTab, scrollTop: number) => void;
  readonly wideActivitySeq?: number | null;
  readonly onOpenWideActivity?: (seq: number | null) => void;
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
    progressPreview,
    activityHint = null,
    taskLabels,
    workerOnline,
    workers = [],
    onOpenWorker,
    onExploreRelations,
    onLocateInList,
    expanded = false,
    onToggleExpanded,
    activeTab,
    onTabChange,
    restoreScrollTop,
    onScrollPositionChange,
    wideActivitySeq = null,
    onOpenWideActivity,
  } = props;

  const [internalTab, setInternalTab] = useState<DetailTab>("overview");
  const tab = activeTab ?? internalTab;
  const setTab = (next: DetailTab): void => {
    if (onTabChange === undefined) setInternalTab(next);
    else onTabChange(next);
  };
  const [jsonMode, setJsonMode] = useState(false);
  const [workerQuickId, setWorkerQuickId] = useState<string | null>(null);
  const [showPendingSkeleton, setShowPendingSkeleton] = useState(false);
  const detailBodyRef = useRef<HTMLDivElement | null>(null);
  const tabScrollRef = useRef<Record<DetailTab, number>>({
    overview: 0,
    activity: 0,
  });
  const progressSummary = summary?.progressSummary ?? null;
  const tabIdPrefix = useId();

  const selectionId = selectedTaskId ?? task?.id ?? null;

  // A new Task selection always starts on Overview with the tabs, not the raw
  // JSON from the previous Task.
  useEffect(() => {
    if (activeTab === undefined) {
      setInternalTab("overview");
    }
    setJsonMode(false);
    setWorkerQuickId(null);
    tabScrollRef.current = { overview: 0, activity: 0 };
  }, [activeTab, selectionId]);

  useLayoutEffect(() => {
    if (detailBodyRef.current !== null) {
      detailBodyRef.current.scrollTop =
        restoreScrollTop ?? tabScrollRef.current[tab];
    }
  }, [restoreScrollTop, selectionId, tab]);

  useEffect(() => {
    if (!loading || task !== null) {
      setShowPendingSkeleton(false);
      return;
    }
    const timer = window.setTimeout(() => setShowPendingSkeleton(true), 200);
    return () => window.clearTimeout(timer);
  }, [loading, task]);

  // Activity belongs to the selected Task; it is read only while Activity is
  // on screen. A `task.activity` hint for this Task re-reads the loaded range,
  // including an item corrected in place at the same `seq` (and beyond the
  // first page).
  const activityVisible = task !== null && (jsonMode ? false : expanded || tab === "activity");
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

  if (jsonMode) {
    return (
      <aside className="detail-pane" aria-label="Task detail">
        <LoadedDetailHeader
          task={task}
          tree={tree}
          loading={loading}
          copyId={() => onCopyText("Task ID", task.id)}
          onCopyText={onCopyText}
          onSelectTask={onSelectTask}
          onClose={onClose}
          jsonMode
          onToggleJson={() => setJsonMode(false)}
          expanded={expanded}
          onToggleExpanded={onToggleExpanded ?? (() => undefined)}
          returnTask={returnTask}
          onReturnTask={onReturnTask}
          onLocateInList={onLocateInList}
        />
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
        <LoadedDetailHeader
          task={task}
          tree={tree}
          loading={loading}
          copyId={() => onCopyText("Task ID", task.id)}
          onCopyText={onCopyText}
          onSelectTask={onSelectTask}
          onClose={onClose}
          jsonMode={false}
          onToggleJson={() => setJsonMode(true)}
          expanded={expanded}
          onToggleExpanded={onToggleExpanded ?? (() => undefined)}
          returnTask={returnTask}
          onReturnTask={onReturnTask}
          onLocateInList={onLocateInList}
        />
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
      <LoadedDetailHeader
        task={task}
        tree={tree}
        loading={loading}
        copyId={() => onCopyText("Task ID", task.id)}
        onCopyText={onCopyText}
        onSelectTask={onSelectTask}
        onClose={onClose}
        jsonMode={false}
        onToggleJson={() => setJsonMode(true)}
        expanded={expanded}
        onToggleExpanded={onToggleExpanded ?? (() => undefined)}
        returnTask={returnTask}
        onReturnTask={onReturnTask}
        onLocateInList={onLocateInList}
      />

      {expanded ? null : (
        <div className="detail-tabs" role="tablist" aria-label="Task detail sections">
          <span className="detail-tab-indicator" data-index={tab === "overview" ? 0 : 1} aria-hidden="true" />
          {tabEntries(task.activityCount).map((entry) => (
            <button
              key={entry.id}
              type="button"
              role="tab"
              id={`${tabIdPrefix}-tab-${entry.id}`}
              className="detail-tab"
              data-active={tab === entry.id}
              aria-selected={tab === entry.id}
              aria-controls={`${tabIdPrefix}-tabpanel`}
              tabIndex={tab === entry.id ? 0 : -1}
              onClick={() => {
                if (detailBodyRef.current !== null) {
                  tabScrollRef.current[tab] = detailBodyRef.current.scrollTop;
                }
                setTab(entry.id);
              }}
            >
              {entry.label}
            </button>
          ))}
        </div>
      )}

      {expanded ? (
        <div className="detail-body detail-body-workbench" data-reading={tab}>
          {error === null ? null : (
            <DetailErrorNotice
              message={error}
              busy={loading}
              onRetry={onRetry}
              onDismiss={onDismissError}
            />
          )}
          {tab === "activity" ? (
            <div className="detail-wide-activity" aria-label="Full Activity timeline">
              <ActivityTabView
                task={task}
                activity={activity}
                onCopyText={onCopyText}
                focusSeq={wideActivitySeq}
              />
            </div>
          ) : (
          <div className="detail-columns">
            <div className="detail-column detail-column-activity" aria-label="Activity column">
              <ActivityTabView
                task={task}
                activity={activity}
                onCopyText={onCopyText}
                focusSeq={wideActivitySeq}
              />
            </div>
            <div className="detail-column detail-column-overview" aria-label="Overview column">
              {progressPreview}
              <OverviewView
                task={task}
                progressSummary={progressSummary}
                tree={tree}
                onCopyText={onCopyText}
                onOpenReport={openReport}
                onSelectTask={onSelectTask}
                taskLabels={taskLabels}
                workerOnline={workerOnline}
                workerRecords={workers}
                refreshing={loading}
                onOpenWorker={(workerId) => setWorkerQuickId(workerId)}
                onExploreRelations={onExploreRelations}
              />
            </div>
          </div>
          )}
        </div>
      ) : (
        <div
          className="detail-body"
          id={`${tabIdPrefix}-tabpanel`}
          role="tabpanel"
          aria-labelledby={`${tabIdPrefix}-tab-${tab}`}
          ref={detailBodyRef}
          onScroll={(event) => {
            tabScrollRef.current[tab] = event.currentTarget.scrollTop;
            onScrollPositionChange?.(tab, event.currentTarget.scrollTop);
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

          {tab === "overview" && (
            <>
              {progressPreview}
              <OverviewView
                task={task}
                progressSummary={progressSummary}
                tree={tree}
                onCopyText={onCopyText}
                onOpenReport={openReport}
                onOpenActivity={() => setTab("activity")}
                onSelectTask={onSelectTask}
                taskLabels={taskLabels}
                workerOnline={workerOnline}
                workerRecords={workers}
                refreshing={loading}
                onOpenWorker={(workerId) => setWorkerQuickId(workerId)}
                onExploreRelations={onExploreRelations}
              />
            </>
          )}
          {tab === "activity" && (
            <ActivityTabView
              task={task}
              activity={activity}
              onCopyText={onCopyText}
              focusSeq={wideActivitySeq}
              onOpenWide={(seq) => onOpenWideActivity?.(seq)}
            />
          )}
        </div>
      )}

    </aside>
  );
}
