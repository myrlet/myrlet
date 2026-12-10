/**
 * One Canvas Task card: six orthogonal visual states distinguishable even in
 * grayscale at 50% zoom.
 *
 * - `dispatched` (standard 136px): 1px soft blue border + top blue wash + outer
 *   glow; Worker/Agent avatar with pulsing blue dot; unified blue progress bar
 *   with subtle shimmer (the ONLY state with live motion).
 * - `queued` (standard 136px): solid ready surface + soft amber border + 1.5px
 *   amber dashed empty circular avatar slot ("awaiting Worker").
 * - `draft` (standard 136px): captured but not released; neutral surface with a
 *   dashed draft mark and a "Not released" footer — never the Held lock.
 * - `held` (standard 136px): fully transparent blueprint (`bg-transparent`)
 *   showing the canvas dot grid + 1.5px crisp dashed border + lock badge.
 * - `finished` (compact 66px): half-height quiet archive capsule, neutral check
 *   badge, single-line title + compact metadata tokens.
 * - `cancelled` (compact 66px): half-height slate card, muted `⊘` glyph in the
 *   cancelled red, strikethrough title + compact metadata tokens.
 *
 * Snapshot-only: selecting a card never swaps in Detail content or changes its
 * footprint.
 */

import {
  ArrowRight,
  Bot,
  GitBranch,
  Lock,
  RotateCcw,
} from "lucide-react";
import { Fragment, memo, useEffect, useRef, useState } from "react";

import { TaskStatusIcon } from "../StatusBadge";

import { shortId } from "../../model/shortId";
import { taskDisplayTitle } from "../../model/taskDisplay";
import { isWorkerOnline, workerLabel } from "../../model/workerPresence";
import type {
  CancelState,
  ProgressSummary,
  SnapshotTaskSummary,
  WorkerRecord,
} from "../../api/types";
import {
  CANCEL_STATE_LABELS,
  TASK_STATUS_META,
  formatCount,
  formatDuration,
  formatProgressCounts,
  formatRelativeTime,
} from "../../format";
import { NODE_WIDTH, nodeHeightFor } from "../workAtlasLayout";
import type { AtlasDensity } from "./atlasViewport";
import { HarnessGlyph } from "../workers/WorkerInventory";
import type { TaskWorkContext } from "../../model/taskContext";

interface AtlasTaskNodeProps {
  readonly task: SnapshotTaskSummary;
  readonly x: number;
  readonly y: number;
  readonly cardWidth?: number;
  readonly cardHeight?: number;
  readonly selected: boolean;
  readonly hovered: boolean;
  readonly dragging: boolean;
  readonly dimmed: boolean;
  /** Dim-mode filter: this card does not match, so it stays in place, muted. */
  readonly filteredOut?: boolean;
  readonly density: AtlasDensity;
  readonly worker: WorkerRecord | undefined;
  readonly taskContext: TaskWorkContext | null;
  /** False while every Task belongs to one Space, so cards omit the token. */
  readonly showSpace?: boolean;
  readonly onHover: (taskId: string | null) => void;
  readonly onSelect: (taskId: string) => void;
}

type SignalTone = "progress" | "missing" | "held" | "queued" | "draft" | "finished" | "cancel";

interface SignalFact {
  readonly text: string;
  readonly ariaText: string;
  readonly tone: SignalTone;
  readonly summary: ProgressSummary | null;
  /** The same facts split into compact metadata tokens (at most 3 render). */
  readonly tokens: readonly string[];
}

function recordedElapsed(task: SnapshotTaskSummary): string | null {
  if (
    task.finishedAtMs === null ||
    !Number.isFinite(task.createdAtMs) ||
    !Number.isFinite(task.finishedAtMs)
  ) {
    return null;
  }
  return formatDuration(task.createdAtMs, task.finishedAtMs);
}

function cancelAnswer(cancelState: CancelState | null): string {
  return cancelState === null
    ? "Cancellation answer not recorded"
    : CANCEL_STATE_LABELS[cancelState];
}

function signalFact(task: SnapshotTaskSummary): SignalFact {
  const single = (text: string, tone: SignalTone): SignalFact => ({
    text,
    ariaText: text,
    tone,
    summary: null,
    tokens: [text],
  });
  switch (task.status) {
    case "draft": {
      return single("Draft · not released for execution", "draft");
    }
    case "held": {
      const blockedCount = task.blockedBy.length;
      return single(
        blockedCount === 0
          ? "Waiting on prerequisites"
          : `Waiting on ${formatCount(blockedCount)} prerequisite ${blockedCount === 1 ? "Task" : "Tasks"}`,
        "held",
      );
    }
    case "queued": {
      return single("Waiting for a Worker to claim", "queued");
    }
    case "dispatched": {
      const summary = task.progressSummary;
      if (summary === null) {
        return {
          text: "Claimed · no progress reported",
          ariaText: "Claimed, no progress reported",
          tone: "missing",
          summary: null,
          tokens: ["Claimed", "no progress reported"],
        };
      }
      const text = `${formatProgressCounts(summary)} steps`;
      return {
        text,
        ariaText: `Reported progress ${text}`,
        tone: "progress",
        summary,
        tokens: [text],
      };
    }
    case "finished": {
      const elapsed = recordedElapsed(task);
      const summary = task.progressSummary;
      const stepsText =
        summary !== null && summary.totalSteps > 0
          ? `${formatProgressCounts(summary)} steps`
          : null;
      const tokens = [stepsText, elapsed].filter((part): part is string => Boolean(part));
      const text = tokens.length > 0 ? tokens.join(" · ") : "End time not recorded";
      return {
        text,
        ariaText: text,
        tone: "finished",
        summary: null,
        tokens: tokens.length > 0 ? tokens : ["End time not recorded"],
      };
    }
    case "cancelled": {
      /* Only a recorded end stamp states a duration. `updatedAtMs` keeps moving
         after the cancellation, so deriving elapsed from it would fabricate a
         duration that was never observed. */
      const elapsed = recordedElapsed(task);
      const answer = cancelAnswer(task.cancelState);
      const noteworthy =
        task.cancelState === "uncertain" ||
        task.cancelState === "failed" ||
        task.cancelState === "unsupported";
      const tokens = [noteworthy && task.cancelState !== "uncertain" ? answer : null, elapsed].filter(
        (part): part is string => Boolean(part),
      );
      const text = tokens.join(" · ");
      return {
        text,
        ariaText: elapsed ? `${answer} · ${elapsed}` : answer,
        tone: "cancel",
        summary: null,
        tokens,
      };
    }
  }
}

/**
 * Up to three card metadata facts. Signal tokens (steps, duration, uncertain
 * cancellation) win so they are never squeezed out; the Worker and Space tokens
 * follow when there is room.
 */
function compactMetaTokens(
  signal: SignalFact,
  workerName: string | null,
  spaceId: string,
  showSpace: boolean,
): readonly string[] {
  const context = [showSpace ? spaceId : null, workerName].filter(
    (token): token is string => token !== null && token !== "" && !signal.tokens.includes(token),
  );
  const available = Math.max(0, 3 - signal.tokens.length);
  const secondary = available > 0 ? [...new Set(context)].slice(-available) : [];
  return [...secondary, ...signal.tokens];
}

/**
 * Unified blue progress bar for dispatched cards: either discrete step segments
 * with a subtle shimmer on the active frontier, or a smooth indeterminate
 * shimmer track while the Harness has not yet reported a plan.
 */
function RunningProgressBar({
  summary,
  animated,
  changedIndex,
}: {
  readonly summary: ProgressSummary | null;
  readonly animated: boolean;
  readonly changedIndex: number | null;
}) {
  if (summary === null) {
    return (
      <span
        className="atlas-progress-track"
        data-indeterminate="true"
        data-static={animated ? undefined : "true"}
        role="progressbar"
        aria-label="Reported progress"
        aria-valuetext="Claimed, no progress reported"
      >
        <span className="atlas-progress-shimmer" aria-hidden="true" />
      </span>
    );
  }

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
    task, x, y, cardWidth, cardHeight: cardHeightProp, selected, hovered, dragging, dimmed, filteredOut = false, density, worker,
    taskContext, showSpace = true, onHover, onSelect,
  } = props;

  const online = isWorkerOnline(worker);
  const compactArchive = task.status === "finished" || task.status === "cancelled";
  const resolvedWidth = cardWidth ?? NODE_WIDTH;
  const cardHeight = cardHeightProp ?? nodeHeightFor(task.status);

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
  const signal = signalFact(task);
  /* At most two relationship tokens accompany the status pill, so the header
     stays a scan line instead of a fact dump. */
  const relationTokens = [
    descendantCount > 0 ? "descendants" : null,
    dependencyCount > 0 && taskContext?.kind !== "blocked" ? "dependencies" : null,
    isRetry ? "retry" : null,
  ]
    .filter((token): token is string => token !== null)
    .slice(0, 2);

  const workerOfflineDispatched =
    task.status === "dispatched" &&
    task.claimedWorkerId !== null &&
    worker !== undefined &&
    !online;

  const updatedText = formatRelativeTime(task.updatedAtMs);
  const claimedWorkerId = task.claimedWorkerId;
  const workerName =
    claimedWorkerId === null
      ? null
      : worker
        ? workerLabel(worker)
        : shortId(claimedWorkerId);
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

  const showContext =
    !compactArchive &&
    taskContext !== null &&
    !(task.status === "held" && taskContext.kind === "blocked");

  const commonProps = {
    role: "button" as const,
    tabIndex: filteredOut ? -1 : 0,
    className: "atlas-node",
    "data-task-id": task.id,
    "data-status": task.status,
    "data-compact-card": compactArchive ? "true" : undefined,
    "data-worker-offline": workerOfflineDispatched ? "true" : undefined,
    "data-selected": selected,
    "data-hovered": hovered,
    "data-dragging": dragging,
    "data-density": density,
    "data-dimmed": dimmed ? "true" : undefined,
    "data-filtered": filteredOut ? "out" : undefined,
    "aria-label": accessibleParts.join(" — "),
    title:
      task.status === "cancelled"
        ? `${title} (${task.id}) — ${cancelAnswer(task.cancelState)}`
        : `${title} (${task.id})`,
    style: {
      width: resolvedWidth,
      height: cardHeight,
      left: 0,
      top: 0,
      transform: `translate3d(${x}px, ${y}px, 0)`,
      cursor: dragging ? "grabbing" : "grab",
    },
    onClick: () => {
      if (!filteredOut) onSelect(task.id);
    },
    onPointerEnter: () => {
      if (!filteredOut) onHover(task.id);
    },
    onPointerLeave: () => onHover(null),
    onKeyDown: (event: React.KeyboardEvent) => {
      if (filteredOut) return;
      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        onSelect(task.id);
      }
    },
  };

  /* ---- Compact half-height archive capsules: Finished & Cancelled ---- */
  if (compactArchive) {
    const isFinished = task.status === "finished";
    const statusWord = isFinished ? "Finished" : "Cancelled";
    const isArchived = task.archivedAtMs != null && Number.isFinite(task.archivedAtMs);
    const hasException = task.status === "cancelled" && task.cancelState === "uncertain";
    /* Archived history stays quiet: the dashed data flag and tooltip carry the
       fact instead of a fourth metadata token. */
    const metaTokens = compactMetaTokens(signal, workerName, task.spaceId, showSpace);
    /* Never render a green completion bar on cancelled Tasks (truthful by design). */
    const hasMicroSteps =
      isFinished && task.progressSummary !== null && task.progressSummary.totalSteps > 0;
    const microPct =
      hasMicroSteps && task.progressSummary
        ? Math.min(
            100,
            Math.round(
              (task.progressSummary.resolvedSteps / task.progressSummary.totalSteps) * 100,
            ),
          )
        : null;

    return (
      <div {...commonProps} data-archived={isArchived ? "true" : undefined}>
        <span
          className="atlas-archive-icon"
          data-status={task.status}
          aria-label={statusWord}
        >
          <TaskStatusIcon status={task.status} size={20} />
        </span>
        <div className="atlas-archive-body">
          <div className="atlas-archive-top">
            <div className="atlas-node-title" title={title}>{title}</div>
            {!isFinished ? (
              <span className="atlas-cancel-label" title={signal.ariaText}>
                {hasException ? "Uncertain" : "Cancelled"}
              </span>
            ) : null}
            {descendantCount > 0 ? (
              <span
                className="atlas-node-descendants tabular"
                title={`Subtasks: ${formatCount(descendantFinished)}/${formatCount(descendantCount)}`}
              >
                <GitBranch size={11} strokeWidth={1.75} aria-hidden="true" />
                {formatCount(descendantFinished)}/{formatCount(descendantCount)}
              </span>
            ) : null}
          </div>
          <div className="atlas-archive-meta">
            <span
              className="atlas-node-signal-text tabular"
              title={[signal.ariaText, isArchived ? "Archived" : null].filter(Boolean).join(" · ")}
            >
              {metaTokens.map((token, idx) => (
                <Fragment key={`${idx}-${token}`}>
                  {idx > 0 ? " " : null}
                  <span className="atlas-meta-token" data-context={!signal.tokens.includes(token) || undefined} title={token}>{token}</span>
                </Fragment>
              ))}
            </span>
          </div>
          <div className="atlas-micro-row" aria-hidden="true">
            {microPct !== null ? (
              <span className="atlas-micro-meter" title={`${task.progressSummary!.resolvedSteps}/${task.progressSummary!.totalSteps} steps`}>
                <span className="atlas-micro-meter-fill" style={{ width: `${microPct}%` }} />
              </span>
            ) : null}
            {task.executorKind !== null ? (
              <span className="atlas-micro-harness">
                <HarnessGlyph kind={task.executorKind} />
              </span>
            ) : null}
            <span className="atlas-micro-updated tabular">{updatedText}</span>
            <span className="atlas-micro-id mono">{shortId(task.id)}</span>
          </div>
        </div>
        <span className="atlas-node-arrow" aria-hidden="true">
          <ArrowRight size={13} strokeWidth={1.75} />
        </span>
      </div>
    );
  }

  /* ---- Standard 136px cards: Dispatched, Queued, Held ---- */
  return (
    <div {...commonProps}>
      {/* 1 — Header: orthogonal avatar/slot/lock anchor + explicit status pill */}
      <div className="atlas-node-meta-row">
        {task.status === "dispatched" ? (
          <span className="atlas-avatar-slot" data-state="running" title={workerTitle || "Running"}>
            {task.executorKind !== null ? (
              <HarnessGlyph kind={task.executorKind} />
            ) : (
              <Bot size={13} strokeWidth={1.85} aria-hidden="true" />
            )}
            <span
              className="atlas-avatar-pulse"
              data-static={workerOfflineDispatched ? "true" : undefined}
              aria-hidden="true"
            />
          </span>
        ) : task.status === "queued" ? (
          <span
            className="atlas-avatar-slot"
            data-state="empty"
            title="Awaiting a Worker to claim"
            aria-hidden="true"
          >
            <svg className="atlas-avatar-dashed-ring" viewBox="0 0 24 24" aria-hidden="true">
              <circle
                cx="12"
                cy="12"
                r="10.75"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.5"
                strokeDasharray="3.2 2.4"
              />
            </svg>
            <span className="atlas-avatar-empty-dot" aria-hidden="true" />
          </span>
        ) : task.status === "draft" ? (
          <span
            className="atlas-draft-marker"
            title="Draft · not released for execution"
            aria-hidden="true"
          >
            <TaskStatusIcon status="draft" size={14} />
          </span>
        ) : (
          <span
            className="atlas-held-lock"
            title="Held on prerequisites"
            aria-hidden="true"
          >
            <Lock size={13} strokeWidth={1.75} />
          </span>
        )}

        {filteredOut ? (
          <span className="atlas-node-related-context" title="Muted by active filter">
            Muted
          </span>
        ) : null}

        <span className="atlas-node-relations">
          {!relationTokens.includes("descendants") ? null : (
            <span
              className="atlas-node-descendants"
              data-active={descendantActive > 0 ? "true" : undefined}
              title={`Subtasks: ${formatCount(descendantFinished)} Finished / ${formatCount(descendantCount)} total${
                descendantActive > 0 ? ` · ${formatCount(descendantActive)} running` : ""
              }`}
            >
              <GitBranch size={11} strokeWidth={1.75} aria-hidden="true" />
              <span className="tabular">
                {formatCount(descendantFinished)}/{formatCount(descendantCount)}
              </span>
            </span>
          )}
          {!relationTokens.includes("dependencies") ? null : (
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
          {!relationTokens.includes("retry") ? null : (
            <span
              className="atlas-node-retry"
              title={`Retried from ${shortId(task.sourceTaskId!)}`}
            >
              <RotateCcw size={10} strokeWidth={2} aria-hidden="true" />
              <span>retry</span>
            </span>
          )}
          <span
            className="atlas-status-pill"
            data-status={task.status}
            aria-label={meta.label}
          >
            <TaskStatusIcon status={task.status} size={11} />
            <span>{meta.label}</span>
          </span>
        </span>
      </div>

      {/* 2 — Title */}
      <div className="atlas-node-title" title={title}>{title}</div>

      {task.status === "held" && task.blockedBy.length > 0 ? (
        <div className="atlas-micro-detail mono" title={`Blocked by ${task.blockedBy.map((d) => d.taskId).join(", ")}`}>
          Blocked: {task.blockedBy.slice(0, 2).map((d) => shortId(d.taskId)).join(", ")}
          {task.blockedBy.length > 2 ? ` +${task.blockedBy.length - 2}` : ""}
        </div>
      ) : (showSpace && task.spaceId) || task.activityCount > 0 ? (
        <div className="atlas-micro-detail tabular">
          {[
            showSpace ? task.spaceId || null : null,
            task.activityCount > 0 ? `${formatCount(task.activityCount)} events` : null,
          ]
            .filter(Boolean)
            .join(" · ")}
        </div>
      ) : null}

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

      {/* 3 — State signal + unified blue progress bar for dispatched */}
      {task.status === "dispatched" ? (
        <div className="atlas-node-running-block">
          <div className="atlas-node-signal-row" data-tone={signal.tone}>
            <span className="atlas-node-signal-text tabular">{signal.text}</span>
            <span className="atlas-node-time tabular" title={`Updated ${updatedText}`}>
              {updatedText}
            </span>
          </div>
          <RunningProgressBar
            summary={signal.summary}
            animated={!workerOfflineDispatched}
            changedIndex={changedStepIndex}
          />
        </div>
      ) : (
        <div className="atlas-node-signal-row" data-tone={signal.tone}>
          <span className="atlas-node-signal-text">{signal.text}</span>
          <span className="atlas-node-time tabular" title={`Updated ${updatedText}`}>
            {updatedText}
          </span>
        </div>
      )}

      {/* 4 — Footer: Worker identity + activity count + hover arrow */}
      <div className="atlas-node-footer">
        {task.status === "draft" ? (
          <span
            className="atlas-node-unclaimed"
            title="Captured draft; trigger it to release it for execution"
          >
            Not released
          </span>
        ) : claimedWorkerId === null ? (
          <span className="atlas-node-unclaimed">Unclaimed</span>
        ) : (
          <span className="atlas-node-claim" title={metaTitle}>
            <span
              className="connection-dot"
              data-state={online ? "online" : "offline"}
              aria-hidden="true"
            />
            <span className="atlas-node-worker-name">{workerName}</span>
          </span>
        )}
        <span className="atlas-node-footer-right">
          <span className="atlas-micro-id mono" title={task.id}>
            {shortId(task.id)}
          </span>
          {workerOfflineDispatched ? (
            <span
              className="atlas-node-offline-pill"
              title="The Worker that claimed this Task is offline"
            >
              Worker offline
            </span>
          ) : null}
          <span className="atlas-node-arrow" aria-hidden="true">
            <ArrowRight size={13} strokeWidth={1.75} />
          </span>
        </span>
      </div>
    </div>
  );
}

export const AtlasTaskNode = memo(AtlasTaskNodeView);
