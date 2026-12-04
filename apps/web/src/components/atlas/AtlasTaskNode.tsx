/**
 * One Board card: a fixed four-part rhythm at a fixed footprint.
 *
 * The card is a Snapshot-only scanning surface. It deliberately does not read
 * Task Detail, so selecting a Task changes the accent and nothing else: the
 * title, status, signal, and footer stay identical. The deeper evidence —
 * Result prose, full step names, ETA, and Activity counts — belongs to the
 * Inspector.
 *
 * Every card states the same four things, in the same places, so scanning the
 * board never jumps:
 *
 * 1. micro-meta — the compact 16px status icon (its Chinese name lives in the
 *    accessible label and hover title), the compact relationship chips (`⑂`
 *    subtree, `dep` dependencies), and the last Hub write;
 * 2. title — at most two lines, full text in the tooltip;
 * 3. one no-wrap signal row for the state, from Snapshot facts only: reported
 *    Progress counts for a dispatched claim, the blocking count while held, the
 *    Worker wait while queued, or the duration since creation for a terminal
 *    Task. A cancellation keeps its reported answer. The terminal duration is
 *    labeled 历时 because the Snapshot carries no claim time; it is never called
 *    handling time. An unrecorded finish time is stated honestly rather than
 *    invented;
 * 4. footer — the minimal claim identity (executor mark, Worker, presence dot)
 *    and a hover-revealed open affordance.
 *
 * The card never invents a count, an estimate, a cancel answer, or a Result.
 * `finished` means only "已结束": the neutral stop icon is paired with the
 * full wording in the accessible name, never a success verdict. Terminal cards
 * keep full contrast because "All" is the default board. In dim mode the card
 * stays in its layout position but renders muted and never takes pointer
 * events.
 */

import { ArrowRight, GitBranch, RotateCcw } from "lucide-react";
import { memo, useEffect, useRef, useState, type CSSProperties } from "react";

import { shortId } from "../../model/shortId";
import { taskDisplayTitle } from "../../model/taskDisplay";
import { isWorkerOnline, workerLabel } from "../../model/workerPresence";
import type {
  CancelState,
  ProgressSummary,
  SnapshotTaskSummary,
  TaskStatus,
  WorkerRecord,
} from "../../api/types";
import {
  CANCEL_STATE_LABELS,
  TASK_STATUS_META,
  formatCount,
  formatProgressCounts,
  formatRelativeTime,
} from "../../format";
import { NODE_HEIGHT, NODE_WIDTH } from "../workAtlasLayout";
import type { AtlasDensity } from "./atlasViewport";
import { HarnessGlyph } from "../workers/WorkerInventory";
import type { TaskWorkContext } from "../../model/taskContext";
import { TaskStatusBadge } from "../StatusBadge";

interface AtlasTaskNodeProps {
  readonly task: SnapshotTaskSummary;
  readonly x: number;
  readonly y: number;
  readonly selected: boolean;
  readonly hovered: boolean;
  readonly dragging: boolean;
  readonly dimmed: boolean;
  /** Dim-mode filter: this card does not match, so it stays in place, muted. */
  readonly filteredOut?: boolean;
  readonly density: AtlasDensity;
  readonly worker: WorkerRecord | undefined;
  readonly taskContext: TaskWorkContext | null;
  readonly onHover: (taskId: string | null) => void;
  readonly onSelect: (taskId: string) => void;
}

const NODE_STYLE = { width: NODE_WIDTH, height: NODE_HEIGHT } as const;

/** Which fact the one signal row states; drives tone styling only. */
type SignalTone = "progress" | "missing" | "held" | "queued" | "finished" | "cancel";

interface SignalFact {
  readonly text: string;
  /** Bounded accessible wording; never the whole report. */
  readonly ariaText: string;
  readonly tone: SignalTone;
  /** Present only for a dispatched claim with a real report: drives the segments. */
  readonly summary: ProgressSummary | null;
}

/**
 * Monospace outcome duration from the Task's own stamps. Same facts and unit
 * rules as `formatDuration`, but seconds and minutes are zero-padded so the
 * card's single outcome line stays aligned under `font-mono`.
 */
function formatOutcomeDuration(elapsedMs: number): string {
  const totalSeconds = Math.max(0, Math.round(elapsedMs / 1_000));
  if (totalSeconds < 60) {
    return `${totalSeconds}s`;
  }
  const pad = (value: number): string => String(value).padStart(2, "0");
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  if (minutes < 60) {
    return `${minutes}m ${pad(seconds)}s`;
  }
  const hours = Math.floor(minutes / 60);
  return `${hours}h ${pad(minutes % 60)}m`;
}

/**
 * Elapsed time between two Task stamps, or `null` when either is missing.
 * The Snapshot has no claim stamp, so this is always time since creation and
 * must never be presented as handling time.
 */
function elapsedBetween(startMs: number, endMs: number): string | null {
  if (!Number.isFinite(startMs) || !Number.isFinite(endMs)) {
    return null;
  }
  return formatOutcomeDuration(endMs - startMs);
}

/** `finished` has its own terminal stamp; never substitute another write. */
function finishedElapsed(task: SnapshotTaskSummary): string | null {
  return task.finishedAtMs === null
    ? null
    : elapsedBetween(task.createdAtMs, task.finishedAtMs);
}

/**
 * The single state-specific fact the card can prove from the Snapshot. Detail
 * fields (Result Markdown, step titles, routing capabilities, ETA) are
 * intentionally absent.
 */
function signalFact(task: SnapshotTaskSummary): SignalFact {
  switch (task.status) {
    case "held": {
      const blockedCount = task.blockedBy.length;
      const text =
        blockedCount === 0
          ? "暂无前置任务明细"
          : `等待 ${formatCount(blockedCount)} 条前置任务`;
      return { text, ariaText: text, tone: "held", summary: null };
    }
    case "queued": {
      const text = "等待 Worker 认领";
      return { text, ariaText: text, tone: "queued", summary: null };
    }
    case "dispatched": {
      const summary = task.progressSummary;
      if (summary === null) {
        return {
          text: "尚未报告进度",
          ariaText: "尚未报告进度",
          tone: "missing",
          summary: null,
        };
      }
      const text = `${formatProgressCounts(summary)} 步`;
      return {
        text,
        ariaText: `已报告进度 ${text}`,
        tone: "progress",
        summary,
      };
    }
    case "finished": {
      const elapsed = finishedElapsed(task);
      const summary = task.progressSummary;
      const stepsText =
        summary !== null && summary.totalSteps > 0
          ? `${formatProgressCounts(summary)} 步`
          : null;
      if (stepsText !== null && elapsed !== null) {
        const text = `${stepsText} · 历时 ${elapsed}`;
        return { text, ariaText: text, tone: "finished", summary: null };
      }
      if (elapsed !== null) {
        const text = `历时 ${elapsed}`;
        return { text, ariaText: text, tone: "finished", summary: null };
      }
      if (stepsText !== null) {
        return {
          text: stepsText,
          ariaText: `已报告进度 ${stepsText}`,
          tone: "finished",
          summary: null,
        };
      }
      return {
        text: "结束时间未记录",
        ariaText: "结束时间未记录",
        tone: "missing",
        summary: null,
      };
    }
    case "cancelled": {
      /* Cancelled is terminal, but the cancellation answer alone says whether
         the Worker could prove the process ended; it stays on the signal line.
         The last Hub write is the cancellation because the state is terminal. */
      const answer = cancelAnswer(task.cancelState);
      const elapsed = elapsedBetween(task.createdAtMs, task.updatedAtMs);
      const text = elapsed === null ? answer : `${answer} · 历时 ${elapsed}`;
      return { text, ariaText: text, tone: "cancel", summary: null };
    }
  }
}

function cancelAnswer(cancelState: CancelState | null): string {
  return cancelState === null
    ? "取消答案未记录"
    : CANCEL_STATE_LABELS[cancelState];
}

/** Icon-only semantic status marker; card surface, border, and beacon carry pre-attentive state. */
function StatusMarker({ status }: { readonly status: TaskStatus }) {
  return <TaskStatusBadge status={status} variant="icon" />;
}

/**
 * One pill per reported step: filled for resolved steps, a single pulsing
 * "next" segment for a partial plan, and a muted track for the rest. An empty
 * plan draws just the empty track. Segments carry no step identity.
 */
function StepSegments({
  summary,
  animated,
  changedIndex,
}: {
  readonly summary: ProgressSummary;
  readonly animated: boolean;
  readonly changedIndex: number | null;
}) {
  const total = Math.max(0, Math.floor(summary.totalSteps));
  const resolved = Math.min(total, Math.max(0, Math.floor(summary.resolvedSteps)));
  if (total === 0) {
    return (
      <span
        className="atlas-node-steps"
        data-empty="true"
        role="progressbar"
        aria-label="Progress"
        aria-valuemin={0}
        aria-valuemax={0}
        aria-valuenow={0}
        aria-valuetext="Empty plan"
      />
    );
  }
  const partial = resolved < total;
  return (
    <span
      className="atlas-node-steps"
      role="progressbar"
      aria-label="Progress"
      aria-valuemin={0}
      aria-valuemax={total}
      aria-valuenow={resolved}
      aria-valuetext={`${resolved} of ${total} steps resolved`}
    >
      {Array.from({ length: total }, (_, index) => (
        <span
          key={index}
          className="atlas-node-step"
          data-static={animated ? undefined : "true"}
          data-changed={index === changedIndex ? "true" : undefined}
          data-state={
            index < resolved ? "filled" : index === resolved && partial ? "next" : "pending"
          }
        />
      ))}
    </span>
  );
}

function AtlasTaskNodeView(props: AtlasTaskNodeProps) {
  const {
    task, x, y, selected, hovered, dragging, dimmed, filteredOut = false, density, worker,
    taskContext, onHover, onSelect,
  } = props;
  const online = isWorkerOnline(worker);
  const progressSignature =
    task.progressSummary === null
      ? "none"
      : `${task.progressSummary.resolvedSteps}/${task.progressSummary.totalSteps}`;
  const previousProgressRef = useRef(progressSignature);
  const [changedStepIndex, setChangedStepIndex] = useState<number | null>(null);
  useEffect(() => {
    const previous = previousProgressRef.current;
    previousProgressRef.current = progressSignature;
    if (previous === progressSignature || previous === "none" || task.progressSummary === null) {
      return;
    }
    const previousResolved = Number.parseInt(previous.split("/")[0] ?? "", 10);
    if (!Number.isFinite(previousResolved) || previousResolved >= task.progressSummary.resolvedSteps) {
      return;
    }
    setChangedStepIndex(previousResolved);
    const timer = window.setTimeout(() => setChangedStepIndex(null), 650);
    return () => window.clearTimeout(timer);
  }, [progressSignature, task.progressSummary]);
  const title = taskDisplayTitle(task);
  const meta = TASK_STATUS_META[task.status];
  const descendantCount = Math.max(0, task.subtree.total - 1);
  const descendantFinished = Math.max(
    0,
    task.subtree.finished - (task.status === "finished" ? 1 : 0),
  );
  const descendantActive = Math.max(
    0,
    task.subtree.dispatched - (task.status === "dispatched" ? 1 : 0),
  );
  const dependencyCount = task.dependencies.length;
  const isRetry = task.sourceTaskId !== null;
  const hasRelationBadge = descendantCount > 0 || dependencyCount > 0 || isRetry;
  const signal = signalFact(task);
  const workerOfflineDispatched =
    task.status === "dispatched" &&
    task.claimedWorkerId !== null &&
    worker !== undefined &&
    !online;
  const progressRatio =
    task.status === "dispatched" &&
    task.progressSummary !== null &&
    task.progressSummary.totalSteps > 0
      ? Math.min(
          100,
          Math.max(
            4,
            Math.round(
              (task.progressSummary.resolvedSteps / task.progressSummary.totalSteps) * 100,
            ),
          ),
        )
      : null;
  const updatedText = formatRelativeTime(task.updatedAtMs);
  const workerName =
    task.claimedWorkerId === null
      ? null
      : worker
        ? workerLabel(worker)
        : shortId(task.claimedWorkerId);
  /* The visible name may be shortened, but the full Worker identity (the whole
     ID when no display name exists) stays reachable in the title and label. */
  const claimedWorkerId = task.claimedWorkerId;
  /* `workerLabel` always falls back to a short ID, so detect a real Admin-set
     display name directly instead of treating that fallback as one. */
  const hasDisplayName = worker !== undefined && (worker.name?.trim() ?? "") !== "";
  const workerTitle =
    workerName === null
      ? ""
      : `Worker ${hasDisplayName ? workerName : (claimedWorkerId ?? workerName)} — ${
          online ? "online" : "offline"
        }` + (task.slotId === null ? "" : ` · ${task.slotId}`);
  const metaTitle =
    workerTitle === "" ? `Updated ${updatedText}` : `${workerTitle} · updated ${updatedText}`;

  const accessibleParts = [`${title} — ${meta.label}`];
  if (descendantCount > 0) {
    accessibleParts.push(
      `${formatCount(descendantCount)} ${descendantCount === 1 ? "descendant" : "descendants"}`,
    );
  }
  if (dependencyCount > 0) {
    accessibleParts.push(
      `${formatCount(dependencyCount)} ${
        dependencyCount === 1 ? "dependency" : "dependencies"
      }`,
    );
  }
  if (signal.ariaText !== meta.label) {
    accessibleParts.push(signal.ariaText);
  }
  if (workerTitle !== "") {
    accessibleParts.push(workerTitle);
  }
  accessibleParts.push(`Updated ${updatedText}`);

  /* A held Task already states its wait on the signal line, so the relation
     context would repeat the same fact. Other contexts (parent, impact,
     duplicate) stay visible because they add information the signal lacks. */
  const showContext =
    taskContext !== null && !(task.status === "held" && taskContext.kind === "blocked");

  return (
    <div
      /* A filtered-out card is a read-only preview: it stays focusable no card
         can tab into and no press can select while the filter is active. */
      role="button" tabIndex={filteredOut ? -1 : 0} className="atlas-node" data-task-id={task.id}
      data-status={task.status}
      data-worker-offline={workerOfflineDispatched ? "true" : undefined}
      data-selected={selected} data-hovered={hovered} data-dragging={dragging} data-density={density}
      data-dimmed={dimmed ? "true" : undefined}
      data-filtered={filteredOut ? "out" : undefined}
      aria-label={accessibleParts.join(" — ")}
      title={`${title} (${task.id})`}
      style={{
        ...NODE_STYLE,
        left: 0,
        top: 0,
        transform: `translate3d(${x}px, ${y}px, 0)`,
        cursor: dragging ? "grabbing" : "grab",
      }}
      onClick={() => {
        if (!filteredOut) onSelect(task.id);
      }}
      onPointerEnter={() => {
        if (!filteredOut) onHover(task.id);
      }}
      onPointerLeave={() => onHover(null)}
      onKeyDown={(event) => {
        if (filteredOut) return;
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          onSelect(task.id);
        }
      }}
    >
      {/* Top 2.5px status / progress edge (A+C visual grammar). */}
      {task.status === "dispatched" || task.status === "queued" || task.status === "cancelled" ? (
        <span
          className="atlas-node-top-edge"
          data-status={task.status}
          data-indeterminate={task.status === "dispatched" && progressRatio === null ? "true" : undefined}
          data-static={workerOfflineDispatched ? "true" : undefined}
          style={progressRatio === null ? undefined : ({ "--edge-progress": `${progressRatio}%` } as CSSProperties)}
          aria-hidden="true"
        />
      ) : null}

      {/* 1 — micro-meta: status icon, compact relations, last write. */}
      <div className="atlas-node-meta-row">
        <StatusMarker status={task.status} />
        {filteredOut ? (
          <span className="atlas-node-related-context">关联上下文</span>
        ) : null}
        <span className="atlas-node-relations">
          {descendantCount === 0 ? null : (
            <span
              className="atlas-node-descendants"
              data-active={descendantActive > 0 ? "true" : undefined}
              title={`子任务：已结束 ${formatCount(descendantFinished)} / 共 ${formatCount(descendantCount)}${
                descendantActive > 0 ? ` · ${formatCount(descendantActive)} 运行中` : ""
              }`}
            >
              <GitBranch size={12} strokeWidth={1.75} aria-hidden="true" />
              <span className="tabular">
                {formatCount(descendantFinished)}/{formatCount(descendantCount)}
              </span>
            </span>
          )}
          {dependencyCount === 0 || taskContext?.kind === "blocked" ? null : (
            <span
              className="atlas-node-deps"
              title={`${formatCount(dependencyCount)} sibling ${
                dependencyCount === 1 ? "dependency" : "dependencies"
              }`}
            >
              <span>dep</span>
              <span className="tabular">{formatCount(dependencyCount)}</span>
            </span>
          )}
          {isRetry ? (
            <span
              className="atlas-node-retry"
              title={`重试自 ${shortId(task.sourceTaskId!)}`}
            >
              <RotateCcw size={10} strokeWidth={2} aria-hidden="true" />
              <span>retry</span>
            </span>
          ) : null}
          <span className="atlas-node-time tabular" title={`Updated ${updatedText}`}>
            {hasRelationBadge ? <span aria-hidden="true">· </span> : null}
            {updatedText}
          </span>
        </span>
      </div>

      {/* 2 — identity: the Task title, clamped to two lines. */}
      <div className="atlas-node-title" title={title}>{title}</div>

      {showContext && taskContext !== null ? (
        <div
          className="atlas-node-context"
          data-kind={taskContext.kind}
          title={[taskContext.text, taskContext.detail].filter(Boolean).join(" · ")}
        >
          <span>{taskContext.text}</span>
          {taskContext.detail === null ? null : (
            <span className="atlas-node-context-detail"> · {taskContext.detail}</span>
          )}
        </div>
      ) : null}

      {/* 3 — exactly one no-wrap line of the state-specific Snapshot signal. */}
      <div className="atlas-node-signal-row" data-tone={signal.tone}>
        {signal.summary === null ? null : (
          <StepSegments
            summary={signal.summary}
            animated={online}
            changedIndex={changedStepIndex}
          />
        )}
        <span className="atlas-node-signal-text">{signal.text}</span>
        {workerOfflineDispatched ? (
          <span className="atlas-node-offline-pill" title="已认领该任务的 Worker 当前离线">
            Worker 离线
          </span>
        ) : null}
      </div>

      {/* 4 — footer: minimal claim identity, activity count, and open affordance. */}
      <div className="atlas-node-footer">
        {claimedWorkerId === null ? <span /> : (
          <span className="atlas-node-claim" title={metaTitle}>
            {task.executorKind === null ? null : (
              <span className="atlas-node-executor" aria-hidden="true">
                <HarnessGlyph kind={task.executorKind} />
              </span>
            )}
            <span className="atlas-node-worker-name">{workerName}</span>
            {task.slotId === null ? null : (
              <span className="atlas-node-slot mono">{task.slotId}</span>
            )}
            <span
              className="connection-dot"
              data-state={online ? "online" : "offline"}
              aria-hidden="true"
            />
          </span>
        )}
        <span className="atlas-node-footer-right">
          {task.activityCount > 0 ? (
            <span
              className="atlas-node-activity-count tabular"
              title={`Hub 已采集 ${formatCount(task.activityCount)} 条执行事件`}
            >
              {formatCount(task.activityCount)} 条
            </span>
          ) : null}
          <span className="atlas-node-arrow" aria-hidden="true">
            <ArrowRight size={14} strokeWidth={1.75} />
          </span>
        </span>
      </div>
    </div>
  );
}

export const AtlasTaskNode = memo(AtlasTaskNodeView);
