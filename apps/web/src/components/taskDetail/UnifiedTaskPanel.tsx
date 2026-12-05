import { Clock3, Crown, Server } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import type { RefObject } from "react";

import type { HubClient } from "../../api/client";
import type { ArtifactMetadata, ProgressSummary, TaskRecord, TaskTreeResponse, WorkerRecord } from "../../api/types";
import { formatDuration } from "../../format";
import { shortId } from "../../model/shortId";
import { isWorkerOnline, workerLabel } from "../../model/workerPresence";
import type { ActivityHint } from "../../state/useTaskActivity";
import { HarnessGlyph, harnessName } from "../workers/WorkerInventory";
import { PlanSection } from "./ExecutionPlan";
import { InlineExecutionDetails } from "./InlineExecutionDetails";
import { InlineTaskDescription } from "./InlineTaskDescription";
import { Relations } from "./OverviewRelations";
import { RecentActivityFeed } from "./RecentActivityFeed";
import { TaskDeliverables, TaskRelatedResources } from "./TaskDeliverables";
import { useTaskDeliverables } from "./useTaskDeliverables";
import { IdValue, MetaCell, TimestampValue } from "./fields";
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

function ExecutionSummary({
  task,
  worker,
  live,
  onOpenWorker,
}: {
  readonly task: TaskRecord;
  readonly worker: WorkerRecord | null;
  readonly live: boolean;
  readonly onOpenWorker?: (workerId: string) => void;
}) {
  const executorKind = task.run?.executorKind ?? task.executorKind;
  const online = worker === null ? null : isWorkerOnline(worker);
  const cancelLabels = {
    uncertain: "执行结果未确认",
    failed: "取消请求失败",
    confirmed: "取消已确认",
    unsupported: "执行器不支持取消",
  } as const;

  const statusLabel = task.cancelState
    ? cancelLabels[task.cancelState]
    : task.run?.endedAtMs != null
      ? "执行已结束"
      : online === false && task.claimedWorkerId
        ? "Worker 离线 · 最后观测"
        : task.status === "dispatched" && task.run?.startedAtMs != null
          ? "执行中"
          : task.status === "dispatched"
            ? "Worker 已认领"
            : task.status === "queued"
              ? "等待 Worker 认领"
              : task.status === "held"
                ? "等待前置任务"
                : "尚未启动";

  const statusTone =
    task.cancelState === "failed" || task.cancelState === "uncertain"
      ? "warn"
      : live
        ? "live"
        : "neutral";

  const duration = formatDuration(task.run?.startedAtMs, task.run?.endedAtMs);
  const startedAt = task.run?.startedAtMs;

  return (
    <section className="exec-summary" aria-label="Execution Summary">
      <div className="exec-summary-top">
        <span className="exec-summary-status" data-tone={statusTone}>
          {live ? <span className="exec-live-dot" aria-hidden="true" /> : null}
          {statusLabel}
        </span>
      </div>

      <div className="task-runtime">
        <span className="task-runtime-fact" title="执行器">
          {executorKind === null ? (
            "执行器未记录"
          ) : (
            <>
              <HarnessGlyph kind={executorKind} />
              {harnessName(executorKind)}
            </>
          )}
        </span>
        <span
          className="task-runtime-fact"
          title={
            worker === null
              ? (task.claimedWorkerId ?? "Worker 未认领")
              : `${workerLabel(worker)} · ${online ? "在线" : "离线"}${task.slotId ? ` · ${task.slotId}` : ""}`
          }
        >
          <Server size={13} strokeWidth={1.75} aria-hidden="true" />
          {worker === null ? (
            task.claimedWorkerId === null ? (
              "未认领"
            ) : (
              shortId(task.claimedWorkerId)
            )
          ) : onOpenWorker ? (
            <button type="button" onClick={() => onOpenWorker(worker.workerId)}>
              {workerLabel(worker)}
            </button>
          ) : (
            workerLabel(worker)
          )}
        </span>
        {(duration !== "—" || startedAt != null) && (
          <span
            className="task-runtime-fact tabular"
            title={duration === "—" ? "记录的执行开始时间" : "执行耗时"}
          >
            <Clock3 size={13} strokeWidth={1.75} aria-hidden="true" />
            {duration === "—" && startedAt != null
              ? `启动于 ${new Date(startedAt).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}`
              : duration}
          </span>
        )}
      </div>

      {task.status === "cancelled" && task.cancelReason ? (
        <p className="exec-summary-note">{task.cancelReason}</p>
      ) : null}
    </section>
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
  workerOnline,
  workerRecords = [],
  refreshing = false,
  detailsTriggerRef,
  onExploreRelations,
  onOpenWorker,
}: UnifiedTaskPanelProps) {
  const fallbackClientRef = useRef<HubClient | null>(activityClient);
  fallbackClientRef.current = activityClient;
  const effectiveClientRef = clientRef ?? fallbackClientRef;
  const effectiveClient = effectiveClientRef.current;

  const [detailsExpanded, setDetailsExpanded] = useState(false);
  const [focusSeq, setFocusSeq] = useState<number | null>(null);
  const [initialErrors, setInitialErrors] = useState(false);
  const detailsSectionRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    setDetailsExpanded(false);
    setFocusSeq(null);
    setInitialErrors(false);
  }, [task.id]);

  const expandInlineDetails = useCallback((opts?: { seq?: number | null; errorsOnly?: boolean }) => {
    setDetailsExpanded(true);
    setFocusSeq(opts?.seq ?? null);
    setInitialErrors(Boolean(opts?.errorsOnly));
    window.requestAnimationFrame(() => {
      detailsSectionRef.current?.scrollIntoView({ block: "nearest", behavior: "smooth" });
    });
  }, []);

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
      onOpenReport={onOpenReport}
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
  const recentSection = (
    <RecentActivityFeed
      client={effectiveClient}
      taskId={task.id}
      activityCount={task.activityCount}
      hint={activityHint}
      live={live}
      workerOffline={online === false}
      onInspectSeq={(seq) => expandInlineDetails({ seq })}
    />
  );

  return (
    <div className="unified-task-panel" data-task-status={task.status}>
      <ExecutionSummary
        task={task}
        worker={worker}
        live={live}
        onOpenWorker={onOpenWorker}
      />

      {deliverablesSection}
      {planSection}
      {recentSection}

      <InlineTaskDescription prompt={task.task.prompt} onCopyText={onCopyText} />
      <TaskRelatedResources related={deliverables.related} />

      {task.blockedBy.length > 0 && onExploreRelations ? (
        <button
          className="task-section-link"
          type="button"
          onClick={() => onExploreRelations(task.id)}
        >
          查看依赖关系
        </button>
      ) : null}

      <Relations
        task={task}
        tree={tree}
        taskLabels={taskLabels}
        onSelectTask={onSelectTask}
      />

      <InlineExecutionDetails
        task={task}
        clientRef={effectiveClientRef}
        activityHint={activityHint}
        expanded={detailsExpanded}
        onToggleExpanded={() => setDetailsExpanded((open) => !open)}
        focusSeq={focusSeq}
        initialErrors={initialErrors}
        onCopyText={onCopyText}
        triggerRef={detailsTriggerRef}
        sectionRef={detailsSectionRef}
      />

      <section className="inspector-metadata" aria-label="任务元数据">
        {task.ownerWorkerId !== null ? (
          <MetaCell label="所有者" icon={<Crown size={12} strokeWidth={1.75} aria-hidden="true" />}>
            <IdValue id={task.ownerWorkerId} empty="未记录" />
          </MetaCell>
        ) : null}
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
