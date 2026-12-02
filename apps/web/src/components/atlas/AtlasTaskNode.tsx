/**
 * One Board card: a fixed four-part rhythm at a fixed footprint.
 *
 * Every card states the same four things, in the same places, so scanning the
 * board never jumps:
 *
 * 1. micro-meta — exactly one semantic state indicator (a pulsing dot for
 *    `dispatched`, the neutral status shape for the other four states), the
 *    compact relationship chips (`⑂` subtree, `dep` dependencies), and the last
 *    Hub write;
 * 2. title — at most two lines, full text in the tooltip;
 * 3. one no-wrap signal row for the state: a segmented Progress bar plus its
 *    reported counts for a dispatched claim, the blocking count while held, the
 *    slot wait while queued, or the final counts and Task-local duration once
 *    handling ended / was cancelled;
 * 4. footer — the executor mark, the claim identity with its presence, and a
 *    hover-revealed open affordance.
 *
 * The card never invents a count, an estimate, a cancel answer, or a Result.
 * `finished` means only "Handling ended": the neutral shape is paired with the
 * full wording in the accessible name, never a success verdict. A cancelled
 * Task keeps its reported cancellation answer on the signal line, because the
 * terminal status alone never proves the Harness process stopped. Terminal cards
 * recede (`data-terminal`) until hover, selection, or focus. In dim mode the
 * card stays in its layout position but renders muted and never takes pointer
 * events.
 */

import {
  AlertTriangle,
  ArrowRight,
  FileText,
  GitBranch,
} from "lucide-react";
import { memo, useEffect, useRef, useState } from "react";

import { shortId } from "../../model/shortId";
import { isWorkerOnline, workerLabel } from "../../model/workerPresence";
import type {
  CancelState,
  ProgressSummary,
  SnapshotTaskSummary,
  TaskRecord,
  TaskStatus,
  WorkerRecord,
} from "../../api/types";
import {
  CANCEL_STATE_LABELS,
  TASK_STATUS_META,
  formatCount,
  formatProgressCounts,
  formatRelativeTime,
  formatStaleEstimate,
} from "../../format";
import { NODE_HEIGHT, NODE_WIDTH } from "../workAtlasLayout";
import type { AtlasDensity } from "./atlasViewport";
import { HarnessGlyph } from "../workers/WorkerInventory";
import { StatusGlyph } from "../StatusBadge";
import type { TaskWorkContext } from "../../model/taskContext";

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
  readonly taskTitles: ReadonlyMap<string, string>;
  readonly taskContext: TaskWorkContext | null;
  /** Authoritative detail, used only when it is this card's own Task. */
  readonly taskDetail?: TaskRecord | null;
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

/** `resolved/total · estimate left`; an unreported estimate stays `—`. */
function progressText(
  summary: ProgressSummary,
  task: SnapshotTaskSummary,
  workerOnline: boolean,
): string {
  const estimate = formatStaleEstimate(
    summary.estimatedRemainingMs,
    task.updatedAtMs,
    workerOnline,
  );
  return `${formatProgressCounts(summary)} · ${estimate?.text ?? "—"}`;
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
 * The Task's own elapsed time, from its creation to the terminal write. Both
 * facts must exist; otherwise the duration is omitted entirely rather than
 * invented. `finished` uses its own `finishedAtMs`; a cancellation has no such
 * stamp, so its last Hub write (`updatedAtMs`, the cancellation) is the
 * terminal fact.
 */
function taskDuration(task: SnapshotTaskSummary): string | null {
  const endedAtMs = task.finishedAtMs ?? task.updatedAtMs;
  if (!Number.isFinite(task.createdAtMs) || !Number.isFinite(endedAtMs)) {
    return null;
  }
  return formatOutcomeDuration(endedAtMs - task.createdAtMs);
}

function signalFact(
  task: SnapshotTaskSummary,
  resultAvailable: boolean,
  taskDetail: TaskRecord | null,
  taskTitles: ReadonlyMap<string, string>,
  contextKind: TaskWorkContext["kind"] | null,
  workerOnline: boolean,
  cancelState: CancelState | null,
): SignalFact {
  switch (task.status) {
    case "held": {
      const blockedCount = task.blockedBy.length;
      const text =
        blockedCount === 0
          ? "Ready to run"
          : contextKind === "blocked"
            ? "前置任务未完成"
            : `等待：${taskTitles.get(task.blockedBy[0].taskId) ?? shortId(task.blockedBy[0].taskId)}${
                blockedCount > 1 ? ` +${formatCount(blockedCount - 1)}` : ""
              }`;
      return { text, ariaText: text, tone: "held", summary: null };
    }
    case "queued": {
      const required = taskDetail?.task.routing.requiredCapabilities ?? [];
      const text =
        required.length === 0
          ? "等待符合条件的 Worker 认领"
          : `能力：${required.join(" / ")}`;
      return { text, ariaText: text, tone: "queued", summary: null };
    }
    case "dispatched": {
      const summary = task.progressSummary;
      if (summary === null) {
        return {
          text: "No progress reported",
          ariaText: "No progress reported",
          tone: "missing",
          summary: null,
        };
      }
      const text = progressText(summary, task, workerOnline);
      const currentStep =
        taskDetail?.progress?.find((step) => step.status === "running") ??
        taskDetail?.progress?.find((step) => step.status === "pending") ??
        null;
      return {
        text: currentStep === null ? text : `${currentStep.title} · ${text}`,
        ariaText: `Progress reported ${text}`,
        tone: "progress",
        summary,
      };
    }
    case "finished": {
      const summary = task.progressSummary;
      /* A finished Task's duration exists only when Hub stamped it; never fall
         back to another timestamp for it. A verified Result outranks the raw
         counts, exactly as before. */
      const duration =
        task.finishedAtMs === null ? null : taskDuration(task);
      if (resultAvailable) {
        const text = `Result available${duration === null ? "" : ` · ${duration}`}`;
        return { text, ariaText: text, tone: "finished", summary: null };
      }
      if (summary === null) {
        const text = `${TASK_STATUS_META.finished.label}${
          duration === null ? "" : ` · ${duration}`
        }`;
        return {
          text,
          ariaText: text,
          tone: "finished",
          summary: null,
        };
      }
      const text = `${formatProgressCounts(summary)} steps${
        duration === null ? "" : ` · ${duration}`
      }`;
      return { text, ariaText: text, tone: "finished", summary: null };
    }
    case "cancelled": {
      /* Cancelled is terminal, but the cancellation answer alone says whether
         the Worker could prove the process ended; it stays on the signal line. */
      const answer =
        cancelState === null ? "" : ` · ${CANCEL_STATE_LABELS[cancelState]}`;
      const summary = task.progressSummary;
      if (summary === null) {
        const text = `${TASK_STATUS_META.cancelled.label}${answer}`;
        return {
          text,
          ariaText: text,
          tone: "cancel",
          summary: null,
        };
      }
      // The same counts the List shows; without a terminal timing fact the
      // duration is omitted rather than invented.
      const duration = taskDuration(task);
      const text = `${TASK_STATUS_META.cancelled.label} at step ${formatProgressCounts(
        summary,
      )}${duration === null ? "" : ` · ${duration}`}${answer}`;
      return { text, ariaText: text, tone: "cancel", summary: null };
    }
  }
}

/** The single semantic indicator for this card's state. */
function StatusIndicator({
  status,
  animated,
}: {
  readonly status: TaskStatus;
  readonly animated: boolean;
}) {
  if (status === "dispatched") {
    return (
      <span className="atlas-node-indicator" data-status={status} aria-hidden="true">
        {animated ? (
          <span className="atlas-node-indicator-pulse" />
        ) : (
          <span className="atlas-node-indicator-static" />
        )}
      </span>
    );
  }
  const meta = TASK_STATUS_META[status];
  return (
    <span className="atlas-node-indicator" data-status={status} aria-hidden="true">
      <StatusGlyph shape={meta.shape} />
    </span>
  );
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
  taskDetail, taskTitles, taskContext, onHover, onSelect,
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
  const title = task.title || task.id;
  const meta = TASK_STATUS_META[task.status];
  const descendantCount = Math.max(0, task.subtree.total - 1);
  const dependencyCount = task.dependencies.length;
  const hasRelationBadge = descendantCount > 0 || dependencyCount > 0;
  const detailForTask = taskDetail && taskDetail.id === task.id ? taskDetail : null;
  /* Detail-only facts colour the visible outcome line while the card keeps its
     prescribed rhythm: a verified Result, and the cancellation answer. */
  const resultAvailable =
    detailForTask !== null &&
    ((detailForTask.resultMarkdown !== null && detailForTask.resultMarkdown !== "") ||
      detailForTask.resultSha256 !== null ||
      detailForTask.resultRecordedAtMs !== null);
  const cancelState = detailForTask?.cancelState ?? task.cancelState;
  const signal = signalFact(
    task,
    resultAvailable,
    detailForTask,
    taskTitles,
    taskContext?.kind ?? null,
    online,
    cancelState,
  );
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
  const hasDocument =
    task.activityCount > 0 ||
    (detailForTask !== null &&
      (detailForTask.harnessSummary !== null || detailForTask.resultMarkdown !== null));
  const showFooter = claimedWorkerId !== null || hasDocument;

  return (
    <div
      /* A filtered-out card is a read-only preview: it stays focusable no card
         can tab into and no press can select while the filter is active. */
      role="button" tabIndex={filteredOut ? -1 : 0} className="atlas-node" data-task-id={task.id}
      data-status={task.status}
      data-terminal={meta.terminal ? "true" : undefined}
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
      {/* 1 — micro-meta: one state indicator, compact relations, last write. */}
      <div className="atlas-node-meta-row">
        <StatusIndicator status={task.status} animated={task.status !== "dispatched" || online} />
        {filteredOut ? (
          <span className="atlas-node-related-context">关联上下文</span>
        ) : null}
        <span className="atlas-node-relations">
          {descendantCount === 0 ? null : (
            <span
              className="atlas-node-descendants"
              title={`${formatCount(descendantCount)} ${
                descendantCount === 1 ? "descendant Task" : "descendant Tasks"
              }`}
            >
              <GitBranch size={12} strokeWidth={1.75} aria-hidden="true" />
              <span className="tabular">{formatCount(descendantCount)}</span>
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
          <span className="atlas-node-time tabular" title={`Updated ${updatedText}`}>
            {hasRelationBadge ? <span aria-hidden="true">· </span> : null}
            {updatedText}
          </span>
        </span>
      </div>

      {/* 2 — identity: the Task title, clamped to two lines. */}
      <div className="atlas-node-title" title={title}>{title}</div>

      {taskContext === null ? null : (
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
      )}

      {/* 3 — exactly one no-wrap line of the signal for this state. */}
      {task.status === "held" && taskContext?.kind === "blocked" ? null : (
        <div className="atlas-node-signal-row" data-tone={signal.tone}>
        {signal.summary === null ? null : (
          <StepSegments
            summary={signal.summary}
            animated={online}
            changedIndex={changedStepIndex}
          />
        )}
        {signal.tone === "held" ? (
          <span className="atlas-node-held-pill">
            <AlertTriangle size={14} strokeWidth={1.75} aria-hidden="true" />
            <span className="atlas-node-signal-text">{signal.text}</span>
          </span>
        ) : (
          <span className="atlas-node-signal-text">{signal.text}</span>
        )}
      </div>
      )}

      {/* 4 — footer: the claim identity and a hover-revealed open affordance. */}
      {showFooter ? (
      <div className="atlas-node-footer">
        {claimedWorkerId === null ? null : (
          <span className="atlas-node-claim" title={metaTitle}>
            {task.executorKind === null ? null : (
              <span className="atlas-node-executor" aria-hidden="true">
                <HarnessGlyph kind={task.executorKind} />
              </span>
            )}
            <span className="atlas-node-worker-name">{workerName}</span>
            <span className="atlas-node-worker-presence">
              {online ? "在线" : "离线"}
            </span>
            <span
              className="connection-dot"
              data-state={online ? "online" : "offline"}
              aria-hidden="true"
            />
          </span>
        )}
        {hasDocument ? (
          <span
            className="atlas-node-document"
            title={
              detailForTask?.resultMarkdown
                ? "有可阅读的结果"
                : detailForTask?.harnessSummary
                  ? "有可阅读的 Harness 摘要"
                  : "有可查看的 Activity"
            }
            aria-label="有可阅读的报告或 Activity"
          >
            <FileText size={12} strokeWidth={1.75} aria-hidden="true" />
          </span>
        ) : null}
        <span className="atlas-node-arrow" aria-hidden="true">
          <ArrowRight size={14} strokeWidth={1.75} />
        </span>
      </div>
      ) : null}
    </div>
  );
}

export const AtlasTaskNode = memo(AtlasTaskNodeView);
