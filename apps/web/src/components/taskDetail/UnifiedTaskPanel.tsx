import { Clock3, Crown, PanelsTopLeft, Server } from "lucide-react";
import type { RefObject } from "react";

import type { ProgressSummary, TaskRecord, TaskTreeResponse, WorkerRecord } from "../../api/types";
import { TASK_STATUS_META, formatDuration } from "../../format";
import { shortId } from "../../model/shortId";
import { isWorkerOnline, workerLabel } from "../../model/workerPresence";
import { HarnessGlyph, harnessName } from "../workers/WorkerInventory";
import { IdValue, MetaCell, TimestampValue } from "./fields";
import { PromptSection } from "./OverviewSections";
import { PlanSection } from "./ExecutionPlan";
import { Relations } from "./OverviewRelations";
import { TaskDeliverables } from "./TaskDeliverables";

export interface UnifiedTaskPanelProps {
  readonly task: TaskRecord;
  readonly progressSummary: ProgressSummary | null;
  readonly tree: TaskTreeResponse | null;
  readonly onCopyText: (label: string, text: string) => void;
  readonly onOpenReport: (markdown: string, recordedAtMs: number | null) => void;
  readonly onOpenDetails: () => void;
  readonly onSelectTask?: (taskId: string) => void;
  readonly taskLabels?: ReadonlyMap<string, string>;
  readonly workerOnline?: ReadonlyMap<string, boolean>;
  readonly workerRecords?: readonly WorkerRecord[];
  readonly onOpenWorker?: (workerId: string) => void;
  readonly onExploreRelations?: (taskId: string) => void;
  readonly refreshing?: boolean;
  readonly detailsTriggerRef?: RefObject<HTMLButtonElement | null>;
}

function ExecutionLifecycle({ task, worker, onOpenWorker }: Pick<UnifiedTaskPanelProps, "task" | "onOpenWorker"> & { readonly worker: WorkerRecord | null }) {
  const executorKind = task.run?.executorKind ?? task.executorKind;
  const online = worker === null ? null : isWorkerOnline(worker);
  const outcome = task.cancelState === "uncertain"
    ? "执行结果未确认"
    : task.cancelState === "failed"
      ? "取消请求失败"
      : task.cancelState === "confirmed"
        ? "取消已确认"
        : task.status === "finished"
          ? "处理已结束"
          : task.status === "dispatched"
            ? online === false ? "Worker 离线 · 最后观测" : task.run?.endedAtMs != null ? "执行已结束" : "Worker 已认领"
            : TASK_STATUS_META[task.status].label;
  const duration = formatDuration(task.run?.startedAtMs, task.run?.endedAtMs);
  return (
    <div className="task-runtime">
      <span className="task-runtime-fact" title="执行器">
        {executorKind === null ? "执行器未记录" : (
          <><HarnessGlyph kind={executorKind} />{harnessName(executorKind)}</>
        )}
      </span>
      <span className="task-runtime-fact" title={worker === null ? "Worker 未认领" : `${workerLabel(worker)} · ${online ? "在线" : "离线"}`}>
        <Server size={13} strokeWidth={1.75} aria-hidden="true" />
        {worker === null ? (task.claimedWorkerId === null ? "未认领" : shortId(task.claimedWorkerId)) : onOpenWorker ? <button type="button" onClick={() => onOpenWorker(worker.workerId)}>{workerLabel(worker)}</button> : workerLabel(worker)}
      </span>
      <span className="task-runtime-fact" title="执行槽位">
        <PanelsTopLeft size={13} strokeWidth={1.75} aria-hidden="true" />
        {task.slotId ?? "未分配"}
      </span>
      <span className="task-runtime-fact" title="执行耗时">
        <Clock3 size={13} strokeWidth={1.75} aria-hidden="true" />
        {duration === "—" ? "耗时未记录" : duration}
      </span>
      <span className="task-runtime-outcome" data-tone={task.status === "cancelled" || task.cancelState === "uncertain" ? "warn" : undefined}>
        {outcome}
      </span>
    </div>
  );
}

export function UnifiedTaskPanel({
  task,
  progressSummary,
  tree,
  onCopyText,
  onOpenReport,
  onOpenDetails,
  onSelectTask,
  taskLabels,
  workerOnline,
  workerRecords = [],
  refreshing = false,
  detailsTriggerRef,
  onExploreRelations,
  onOpenWorker,
}: UnifiedTaskPanelProps) {
  const worker = task.claimedWorkerId === null
    ? null
    : workerRecords.find((item) => item.workerId === task.claimedWorkerId) ?? null;
  const online = task.claimedWorkerId === null
    ? undefined
    : workerOnline?.get(task.claimedWorkerId) ?? (worker === null ? undefined : isWorkerOnline(worker));
  const terminal = TASK_STATUS_META[task.status].terminal;
  return (
    <div className="unified-task-panel" data-task-status={task.status}>
      <section className="task-identity" aria-label="任务执行状态">
        <div className="task-identity-head">
          <span className="task-status-line">
            <span className="task-status-dot" data-status={task.status} aria-hidden="true" />
            {TASK_STATUS_META[task.status].label}
          </span>
          {terminal ? <span className="task-terminal-note">处理已结束 · 不是成功/失败判定</span> : null}
        </div>
        <ExecutionLifecycle task={task} worker={worker} onOpenWorker={onOpenWorker} />
        {task.status === "cancelled" && task.cancelReason && <span className="task-section-meta">{task.cancelReason}</span>}
      </section>

      <TaskDeliverables task={task} onOpenReport={onOpenReport} />
      <PlanSection
        key={`${task.id}:${task.status}`}
        status={task.status}
        steps={task.progress}
        summary={progressSummary}
        live={task.status === "dispatched" && online !== false}
      />

      <PromptSection key={task.id} prompt={task.task.prompt} onCopyText={onCopyText} />
      {task.blockedBy.length > 0 && onExploreRelations && <button className="task-section-link" type="button" onClick={() => onExploreRelations(task.id)}>查看依赖关系</button>}
      <Relations
        task={task}
        tree={tree}
        taskLabels={taskLabels}
        onSelectTask={onSelectTask}
      />

      <section className="inspector-metadata" aria-label="任务元数据">
        <button ref={detailsTriggerRef} type="button" className="task-section-link task-diagnostics-link" onClick={onOpenDetails}>执行详情</button>
        <MetaCell label="所有者" icon={<Crown size={12} strokeWidth={1.75} aria-hidden="true" />}>
          <IdValue id={task.ownerWorkerId} empty="未记录" />
        </MetaCell>
        <MetaCell label="最后更新" icon={<Clock3 size={12} strokeWidth={1.75} aria-hidden="true" />}>
          <span className="detail-updated-row">
            <TimestampValue ms={task.updatedAtMs} />
            {refreshing ? <span className="detail-refreshing" role="status">更新中…</span> : null}
          </span>
        </MetaCell>
      </section>
    </div>
  );
}
