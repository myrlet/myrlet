/**
 * Overview: where the Task currently stands, in the order an operator reads it.
 *
 * 1. the Harness Progress as a horizontal mini stepper (`OverviewStepper`),
 * 2. the blocking callout when the Task is held or has unfinished blockers,
 * 3. the Harness Summary (`OverviewSections`, only without a Result),
 * 4. a 2×2 Worker / Workspace / Owner / Updated grid,
 * 5. inline relations (`OverviewRelations`),
 * 6. the Prompt (`OverviewSections`, clamped to two lines).
 *
 * A latest Result still leads a finished Task and appears in the supporting
 * area otherwise. Nothing here predicts remaining time or infers a step time
 * the Harness did not report.
 */

import { AlertTriangle, Clock3, Crown, Hash, LoaderCircle, Tag } from "lucide-react";

import type {
  BlockingDependency,
  ProgressSummary,
  TaskRecord,
  TaskStatus,
  TaskTreeResponse,
  WorkerRecord,
} from "../../api/types";
import { CANCEL_STATE_LABELS, TASK_STATUS_META, formatRelativeTime } from "../../format";
import { shortId } from "../../model/shortId";
import { descendantCounts, descendantUnfinishedCount } from "../../model/subtree";
import { displayCancelReason } from "../../model/taskContext";
import { isWorkerOnline, workerLabel } from "../../model/workerPresence";
import { ResultPreview } from "../ResultPreview";
import { TaskStatusBadge } from "../StatusBadge";
import { HarnessGlyph, harnessName } from "../workers/WorkerInventory";
import { IdValue, MetaCell, TimestampValue } from "./fields";
import { MiniStepper } from "./OverviewStepper";
import { HarnessSummary, PromptSection } from "./OverviewSections";
import { Relations } from "./OverviewRelations";

export interface OverviewViewProps {
  readonly task: TaskRecord;
  /** Derived Progress counts from the Snapshot task summary. */
  readonly progressSummary: ProgressSummary | null;
  /** Bounded tree read, so relations resolve real titles and statuses. */
  readonly tree: TaskTreeResponse | null;
  readonly onCopyText: (label: string, text: string) => void;
  /** Opens a report in the workspace's main reading column. */
  readonly onOpenReport: (markdown: string, recordedAtMs: number | null) => void;
  /** Opens a related Task; used by blockers and relations. */
  readonly onSelectTask?: (taskId: string) => void;
  /** Display titles keyed by Task id from the loaded Snapshot. */
  readonly taskLabels?: ReadonlyMap<string, string>;
  /** Current Worker presence keyed by Worker id. */
  readonly workerOnline?: ReadonlyMap<string, boolean>;
  readonly workerRecords?: readonly WorkerRecord[];
  readonly refreshing?: boolean;
  /** Opens the Workers surface focused on that Worker. */
  readonly onOpenWorker?: (workerId: string) => void;
  /** Opens this Task in Canvas so its relationships can be explored. */
  readonly onExploreRelations?: (taskId: string) => void;
}

/** Order unresolved prerequisites by the state that is closer to running. */
const BLOCKING_STATUS_ORDER: Readonly<Record<TaskStatus, number>> = {
  dispatched: 0,
  queued: 1,
  held: 2,
  finished: 3,
  cancelled: 4,
};

const SOURCE_STATUS_LABELS: Readonly<Record<TaskStatus, string>> = {
  held: "已暂停等待",
  queued: "等待认领",
  dispatched: "已派发",
  finished: "处理结束",
  cancelled: "已取消",
};

function sortedBlocking(blockedBy: readonly BlockingDependency[]): BlockingDependency[] {
  return [...blockedBy].sort(
    (left, right) =>
      BLOCKING_STATUS_ORDER[left.status] - BLOCKING_STATUS_ORDER[right.status] ||
      left.taskId.localeCompare(right.taskId),
  );
}

/* --------------------------------------------------------------------- */
/* 2. Blocking callout                                                    */
/* --------------------------------------------------------------------- */

function BlockedCallout({
  task,
  tree,
  taskLabels,
  onSelectTask,
  onExploreRelations,
}: {
  readonly task: TaskRecord;
  readonly tree: TaskTreeResponse | null;
  readonly taskLabels?: ReadonlyMap<string, string>;
  readonly onSelectTask?: (taskId: string) => void;
  readonly onExploreRelations?: (taskId: string) => void;
}) {
  if (task.status !== "held" && task.blockedBy.length === 0) {
    return null;
  }
  if (task.blockedBy.length === 0) {
    return (
      <section className="overview-blocked" aria-label="Blocking dependencies">
        <div className="overview-blocked-head">
          <AlertTriangle size={13} strokeWidth={1.75} aria-hidden="true" />
          <span>No blocking dependency is recorded for this Held Task.</span>
        </div>
      </section>
    );
  }

  const ordered = sortedBlocking(task.blockedBy);
  const relatedById = new Map(
    [...(tree?.tasks ?? []), ...(tree?.related ?? [])].map((entry) => {
      const title = "task" in entry ? entry.task.title : entry.title;
      return [entry.id, title] as const;
    }),
  );
  for (const [taskId, title] of taskLabels ?? []) {
    if (title.trim() !== "") relatedById.set(taskId, title);
  }
  return (
    <section className="overview-blocked" aria-label="Blocking dependencies">
      <div className="overview-blocked-head">
        <AlertTriangle size={13} strokeWidth={1.75} aria-hidden="true" />
        <span>
          {ordered.length === 1
            ? "1 prerequisite unfinished"
            : `${ordered.length} prerequisites unfinished`}
        </span>
        <span className="header-spacer" />
        <button
          type="button"
          className="button button-sm button-ghost overview-relation-link"
          onClick={() => onExploreRelations?.(task.id)}
          disabled={onExploreRelations === undefined}
        >
          查看依赖关系
        </button>
      </div>
      <ul className="dep-list">
        {ordered.map((dependency) => (
          <li key={dependency.taskId}>
            <div className="dep-card">
              <button
                type="button"
                className="dep-card-main"
                onClick={() => onSelectTask?.(dependency.taskId)}
                disabled={onSelectTask === undefined}
                aria-label={`Open blocking Task ${dependency.taskId}`}
                title={dependency.taskId}
              >
                <span className="dep-card-title truncate">
                  {relatedById.get(dependency.taskId) || "未加载名称的任务"}
                </span>
                <span className="dep-card-id mono">{shortId(dependency.taskId)}</span>
              </button>
              <TaskStatusBadge status={dependency.status} compact />
            </div>
          </li>
        ))}
      </ul>
    </section>
  );
}

function QueuedSituation({ task }: { readonly task: TaskRecord }) {
  if (task.status !== "queued") {
    return null;
  }
  const required = task.task.routing.requiredCapabilities ?? [];
  return (
    <section className="overview-situation" aria-label="Queued Task situation">
      <div>
        <strong>等待符合条件的 Worker 认领</strong>
        <span>Hub 已完成提交，目前没有可见的认领记录。</span>
      </div>
      {required.length === 0 ? (
        <span className="muted">没有记录必需能力</span>
      ) : (
        <div className="overview-capability-row">
          <span>要求能力</span>
          {required.map((capability) => (
            <span key={capability} className="capability-chip">
              {capability}
            </span>
          ))}
        </div>
      )}
    </section>
  );
}

function childExecutionLabel(child: TaskRecord): string {
  if (child.status !== "dispatched") {
    return TASK_STATUS_META[child.status].label;
  }
  const running = child.progress?.some((step) => step.status === "running") ?? false;
  return running ? "执行中" : "已派发";
}

function SubtaskSituation({
  task,
  tree,
  taskLabels,
  onSelectTask,
}: {
  readonly task: TaskRecord;
  readonly tree: TaskTreeResponse | null;
  readonly taskLabels?: ReadonlyMap<string, string>;
  readonly onSelectTask?: (taskId: string) => void;
}) {
  const descendants = descendantCounts(task.subtree, task.status);
  if (descendants.total === 0) {
    return null;
  }
  const children = (tree?.tasks ?? []).filter(
    (entry) => entry.task.parentTaskId === task.id && entry.id !== task.id,
  );
  const unfinished = children.filter((entry) =>
    ["held", "queued", "dispatched"].includes(entry.status),
  );
  const unfinishedCount = descendantUnfinishedCount(task.subtree, task.status);
  const rows = [
    ["处理结束", descendants.finished],
    ["已派发", descendants.dispatched],
    ["等待", descendants.queued + descendants.held],
    ["已取消", descendants.cancelled],
  ] as const;
  return (
    <section className="overview-situation overview-subtasks" aria-label="Subtask summary">
      <div>
        <strong>
          {TASK_STATUS_META[task.status].terminal
            ? "父任务处理已结束"
            : `父任务：${TASK_STATUS_META[task.status].label}`}
        </strong>
        <span>子树中仍有 {unfinishedCount} 条未结束任务。</span>
      </div>
      {unfinished.length === 0 ? null : unfinished.length === 1 ? (
        <button
          type="button"
          className="overview-child-link"
          onClick={() => onSelectTask?.(unfinished[0].id)}
        >
          <span>
            {childExecutionLabel(unfinished[0])}：
            {unfinished[0].task.title || taskLabels?.get(unfinished[0].id) || shortId(unfinished[0].id)}
          </span>
          <span aria-hidden="true">›</span>
        </button>
      ) : (
        <details className="overview-child-menu">
          <summary>{unfinished.length} 条未结束子任务</summary>
          <ul>
            {unfinished.map((child) => (
              <li key={child.id}>
                <button type="button" onClick={() => onSelectTask?.(child.id)}>
                  <span>{child.task.title || taskLabels?.get(child.id) || shortId(child.id)}</span>
                  <span>{childExecutionLabel(child)}</span>
                </button>
              </li>
            ))}
          </ul>
        </details>
      )}
      <div className="overview-subtask-counts">
        {rows.map(([label, count]) => (
          <span key={label} className="tabular">
            {label} <strong>{count}</strong>
          </span>
        ))}
      </div>
    </section>
  );
}

function CancellationNotice({ task }: { readonly task: TaskRecord }) {
  if (task.status !== "cancelled") {
    return null;
  }
  const answer =
    task.cancelState === null ? null : CANCEL_STATE_LABELS[task.cancelState];
  const reason =
    task.cancelReason === null || task.cancelReason === ""
      ? null
      : displayCancelReason(task.cancelReason);
  if (answer === null && reason === null) {
    return null;
  }
  return (
    <section className="overview-cancel-reason" aria-label="Recorded cancellation">
      <span className="workspace-context-kicker">取消记录</span>
      {answer === null ? null : <p className="overview-cancel-state">{answer}</p>}
      {reason === null ? null : <p>{reason}</p>}
    </section>
  );
}

function SourceSummary({
  task,
  worker,
  progressSummary,
  onOpenReport,
  onOpenWorker,
}: {
  readonly task: TaskRecord;
  readonly worker: WorkerRecord | null;
  readonly progressSummary: ProgressSummary | null;
  readonly onOpenReport: (markdown: string, recordedAtMs: number | null) => void;
  readonly onOpenWorker?: (workerId: string) => void;
}) {
  const activeStep =
    task.progress?.find((step) => step.status === "running") ??
    task.progress?.find((step) => step.status === "blocked") ??
    null;
  const executorKind = task.executorKind ?? task.run?.executorKind ?? null;
  return (
    <section className="overview-source-grid" aria-label="Current facts by source">
      <div data-source="hub">
        <span className="workspace-context-kicker">HUB</span>
        <strong>{SOURCE_STATUS_LABELS[task.status]}</strong>
        <span>{task.cancelReason ?? "任务协调状态"}</span>
      </div>
      <div data-source="worker">
        <span className="workspace-context-kicker">WORKER</span>
        <strong>
          {worker === null ? (
            "未认领"
          ) : (
            <button
              type="button"
              className="overview-source-worker"
              onClick={() => onOpenWorker?.(worker.workerId)}
            >
              {workerLabel(worker)}
            </button>
          )}
        </strong>
        <span>
          {worker === null
            ? "没有 Worker 联系记录"
            : `${isWorkerOnline(worker) ? "在线" : "离线"} · 最后联系 ${formatRelativeTime(
                worker.lastSeenAtMs,
              )}`}
        </span>
      </div>
      <div data-source="harness">
        <span className="workspace-context-kicker">HARNESS</span>
        <strong className="overview-harness-identity">
          {executorKind === null ? (
            <span>未知执行器</span>
          ) : (
            <>
              <span className="overview-harness-glyph" aria-hidden="true">
                <HarnessGlyph kind={executorKind} />
              </span>
              <span>{harnessName(executorKind)}</span>
            </>
          )}
        </strong>
        <span>
          {progressSummary === null
            ? "暂无进度"
            : `最近报告 ${progressSummary.resolvedSteps}/${progressSummary.totalSteps} 步`}
          {activeStep === null ? "" : ` · ${activeStep.title}`}
        </span>
        {task.harnessSummary === null ? null : (
          <button
            type="button"
            className="overview-source-link"
            data-report-trigger="true"
            onClick={() => onOpenReport(task.harnessSummary ?? "", null)}
          >
            阅读摘要
          </button>
        )}
      </div>
    </section>
  );
}

/* --------------------------------------------------------------------- */
/* Overview                                                               */
/* --------------------------------------------------------------------- */

export function OverviewView({
  task,
  progressSummary,
  tree,
  onCopyText,
  onOpenReport,
  onSelectTask,
  taskLabels,
  workerOnline,
  workerRecords = [],
  refreshing = false,
  onOpenWorker,
  onExploreRelations,
}: OverviewViewProps) {
  const definition = task.task;
  const hasResult = task.resultMarkdown !== null;
  const resultLeads = task.status === "finished" && hasResult;
  const showsEmptyResult = task.status === "finished" && !hasResult;
  const showSummary = !hasResult && task.harnessSummary !== null;
  const claimedWorker =
    task.claimedWorkerId === null
      ? null
      : workerRecords.find((worker) => worker.workerId === task.claimedWorkerId) ?? null;

  const resultPreview = hasResult ? (
    <ResultPreview
      markdown={task.resultMarkdown ?? ""}
      recordedAtMs={task.resultRecordedAtMs}
      onCopyText={onCopyText}
      onOpenReader={() => onOpenReport(task.resultMarkdown ?? "", task.resultRecordedAtMs)}
    />
  ) : null;
  const hasBlocking = task.status === "held" || task.blockedBy.length > 0;
  const hasUnfinishedChildren = descendantUnfinishedCount(task.subtree, task.status) > 0;
  const sourceSummary = (
    <SourceSummary
      task={task}
      worker={claimedWorker}
      progressSummary={progressSummary}
      onOpenReport={onOpenReport}
      onOpenWorker={onOpenWorker}
    />
  );
  const blockedCallout = (
    <BlockedCallout
      task={task}
      tree={tree}
      taskLabels={taskLabels}
      onSelectTask={onSelectTask}
      onExploreRelations={onExploreRelations}
    />
  );
  const subtaskSituation = (
    <SubtaskSituation
      task={task}
      tree={tree}
      taskLabels={taskLabels}
      onSelectTask={onSelectTask}
    />
  );

  return (
    <>
      <CancellationNotice task={task} />

      {hasBlocking ? blockedCallout : hasUnfinishedChildren ? subtaskSituation : sourceSummary}

      {hasBlocking || hasUnfinishedChildren ? sourceSummary : null}

      {resultLeads ? resultPreview : null}

      <QueuedSituation task={task} />

      {hasBlocking ? null : blockedCallout}

      {hasUnfinishedChildren ? null : subtaskSituation}

      <MiniStepper
        task={task}
        progressSummary={progressSummary}
        workerOnline={
          task.claimedWorkerId === null
            ? false
            : workerOnline?.get(task.claimedWorkerId) ?? false
        }
      />

      <div className="meta-grid-2x2">
        <MetaCell label="Task ID" icon={<Hash size={12} strokeWidth={1.75} aria-hidden="true" />}>
          <IdValue id={shortId(task.id)} empty="—" />
        </MetaCell>
        <MetaCell label="Workspace" icon={<Tag size={12} strokeWidth={1.75} aria-hidden="true" />}>
          <span className={definition.workspaceId === "" ? "cell-empty" : undefined}>
            {definition.workspaceId === "" ? "—" : definition.workspaceId}
          </span>
        </MetaCell>
        <MetaCell label="Owner" icon={<Crown size={12} strokeWidth={1.75} aria-hidden="true" />}>
          <IdValue id={task.ownerWorkerId} empty="— (no owner)" />
        </MetaCell>
        <MetaCell label="Updated" icon={<Clock3 size={12} strokeWidth={1.75} aria-hidden="true" />}>
          <span className="detail-updated-row">
            <TimestampValue ms={task.updatedAtMs} />
            {refreshing ? (
              <LoaderCircle
                className="detail-refresh-spinner"
                size={12}
                strokeWidth={1.75}
                aria-label="Refreshing Task"
              />
            ) : null}
          </span>
        </MetaCell>
      </div>

      {showSummary ? (
        <HarnessSummary
          key={`summary:${task.id}`}
          summary={task.harnessSummary ?? ""}
          onCopyText={onCopyText}
          onOpenReport={() => onOpenReport(task.harnessSummary ?? "", null)}
        />
      ) : null}

      {resultLeads ? null : resultPreview}

      {showsEmptyResult ? (
        <section className="detail-section" aria-label="Task result">
          <h3 className="detail-section-title">Result</h3>
          <p className="detail-empty">No Result was written for this Task.</p>
        </section>
      ) : null}

      <Relations
        task={task}
        tree={tree}
        taskLabels={taskLabels}
        excludeTaskIds={new Set(task.blockedBy.map((dependency) => dependency.taskId))}
        onSelectTask={onSelectTask}
      />

      <PromptSection key={`prompt:${task.id}`} prompt={definition.prompt} onCopyText={onCopyText} />
    </>
  );
}
