/**
 * One Board card.
 *
 * A card states the Task title, its subtree summary, the actual Harness that
 * holds the claim, and one truthful footer line. An explicit `Progress` label
 * carries the latest Harness report's derived counts when one exists; otherwise
 * only a fact the status badge does not already imply earns the line — a
 * blocking count, a cancellation answer, Result availability, or the actual
 * finish time. The
 * authoritative Task detail sharpens the card only when it belongs to this
 * card's Task: it can confirm a cancel answer or a Result, and it alone can
 * supply the run start used for elapsed time. The bounded Snapshot summary
 * alone never invents a cancel answer, a Result, or a run start.
 */

import { shortId } from "../../model/shortId";
import { isWorkerOnline, workerLabel } from "../../model/workerPresence";
import type { SnapshotTaskSummary, TaskRecord, WorkerRecord } from "../../api/types";
import {
  CANCEL_STATE_LABELS,
  EXECUTOR_KIND_LABELS,
  TASK_STATUS_META,
  formatCount,
  formatDuration,
  formatEstimate,
  formatProgressCounts,
  formatRelativeTime,
} from "../../format";
import { NODE_HEIGHT, NODE_WIDTH } from "../workAtlasLayout";
import type { AtlasDensity } from "./atlasViewport";
import { ProgressMeter } from "../ProgressMeter";
import { TaskStatusBadge } from "../StatusBadge";

interface AtlasTaskNodeProps {
  readonly task: SnapshotTaskSummary;
  readonly x: number;
  readonly y: number;
  readonly selected: boolean;
  readonly hovered: boolean;
  readonly dragging: boolean;
  readonly dimmed: boolean;
  readonly density: AtlasDensity;
  readonly worker: WorkerRecord | undefined;
  /** Authoritative detail, used only when it is this card's own Task. */
  readonly taskDetail?: TaskRecord | null;
  readonly onHover: (taskId: string | null) => void;
  readonly onSelect: (taskId: string) => void;
}

const NODE_STYLE = { width: NODE_WIDTH, height: NODE_HEIGHT } as const;

/** Which fact the footer states; drives the tone styling only. */
type FooterTone = "progress" | "missing" | "blocked" | "cancel" | "result" | "ended";

interface FooterFact {
  /** Optional explicit label; `Progress` whenever the line reports Progress. */
  readonly label: string | null;
  readonly text: string;
  /** Bounded accessible wording; never the whole report. */
  readonly ariaText: string;
  readonly tone: FooterTone;
  readonly live: boolean;
}

/**
 * Derived Progress counts from the latest accepted Harness report.
 *
 * The card shows the Hub's summary verbatim: resolved/total counts, the
 * percentage only when the report has steps, and the Harness's own remaining
 * estimate only when it reported one (zero stays `0s`). It never names a
 * current step, a step title, or an estimate the Harness did not send.
 */
/**
 * Whether the card draws the supplemental Progress meter.
 *
 * The meter restates a labelled report. A card whose footer does not state
 * Progress (a cancelled Task speaking only about its cancellation) therefore
 * gets no meter, rather than an unattributed bar the reader has to guess at.
 */
function meterFor(
  task: SnapshotTaskSummary,
  footer: FooterFact | null,
): SnapshotTaskSummary["progressSummary"] {
  return footer?.tone === "progress" ? task.progressSummary : null;
}

function progressFooter(task: SnapshotTaskSummary): FooterFact | null {
  const summary = task.progressSummary;
  if (summary === null) {
    return null;
  }
  const parts = [formatProgressCounts(summary)];
  if (summary.percentage !== null) {
    parts.push(`${summary.percentage}%`);
  }
  if (summary.estimatedRemainingMs !== null) {
    parts.push(`${formatEstimate(summary.estimatedRemainingMs)} left`);
  }
  const text = parts.join(" · ");
  return {
    label: "Progress",
    text,
    ariaText: `Progress reported ${text}`,
    tone: "progress",
    live: true,
  };
}

/**
 * The one footer line a card earns. Status-specific claim facts win over a
 * stale report; `queued` and an unblocked `held` stay quiet rather than repeat
 * the badge.
 */
function footerFact(
  task: SnapshotTaskSummary,
  taskDetail: TaskRecord | null | undefined,
): FooterFact | null {
  const detail = taskDetail && taskDetail.id === task.id ? taskDetail : null;

  switch (task.status) {
    case "cancelled": {
      // The detail record owns the cancellation answer; a stale Progress left
      // over from before the cancel must not speak for the Task, so without a
      // confirmed answer the card stays quiet.
      if (detail !== null && detail.cancelState !== null) {
        const text = CANCEL_STATE_LABELS[detail.cancelState];
        return { label: null, text, ariaText: text, tone: "cancel", live: false };
      }
      return null;
    }
    case "finished": {
      // Any verified Result fact the detail read carries outranks a report.
      if (
        detail !== null &&
        ((detail.resultMarkdown !== null && detail.resultMarkdown !== "") ||
          detail.resultSha256 !== null ||
          detail.resultRecordedAtMs !== null)
      ) {
        return {
          label: null,
          text: "Result available",
          ariaText: "Result available",
          tone: "result",
          live: false,
        };
      }
      const progress = progressFooter(task);
      if (progress !== null) {
        return progress;
      }
      const finishedAtMs = task.finishedAtMs ?? detail?.finishedAtMs ?? null;
      if (finishedAtMs === null) {
        return null;
      }
      return {
        label: null,
        text: `Handling ended ${formatRelativeTime(finishedAtMs)}`,
        ariaText: "Handling ended",
        tone: "ended",
        live: false,
      };
    }
    case "held": {
      const blockedCount = task.blockedBy.length;
      if (blockedCount === 0) {
        return null;
      }
      const text = `Blocked by ${formatCount(blockedCount)} ${
        blockedCount === 1 ? "task" : "tasks"
      }`;
      return { label: null, text, ariaText: text, tone: "blocked", live: false };
    }
    case "queued":
      return null;
    case "dispatched": {
      // A claim with no report states that plainly instead of repeating the
      // badge; the explicit `Progress` label belongs to an actual report.
      return (
        progressFooter(task) ?? {
          label: null,
          text: "No progress reported",
          ariaText: "No progress reported",
          tone: "missing",
          live: false,
        }
      );
    }
  }
}

export function AtlasTaskNode(props: AtlasTaskNodeProps) {
  const {
    task, x, y, selected, hovered, dragging, dimmed, density, worker, taskDetail,
    onHover, onSelect,
  } = props;
  const online = isWorkerOnline(worker);
  const title = task.title || task.id;
  const statusLabel = TASK_STATUS_META[task.status].label;
  const descendantCount = Math.max(0, task.subtree.total - 1);
  const finishedDescendants = Math.max(
    0,
    task.subtree.finished - (task.status === "finished" ? 1 : 0),
  );
  const detailForTask = taskDetail && taskDetail.id === task.id ? taskDetail : null;
  const footer = footerFact(task, detailForTask);
  const meterSummary = meterFor(task, footer);
  /* The claim's configured Harness kind is the actual one; a selected Task's run
     record may confirm it. A Slot is an execution unit, never a Harness, so it
     is never substituted when the kind is unknown. */
  const harnessKind = task.executorKind ?? detailForTask?.run?.executorKind ?? null;
  const harnessLabel = harnessKind === null ? null : EXECUTOR_KIND_LABELS[harnessKind];
  /* Only a real Harness is called a Harness. The plain Process executor and an
     unknown kind stay generic, so the card never claims a Harness it cannot
     prove. */
  const executorLabel =
    harnessKind === "claude" || harnessKind === "codex" || harnessKind === "pi"
      ? "Harness"
      : "Executor";
  /* The executor and its latest action belong to an active claim, so only a
     dispatched card states them; terminal and not-yet-claimed cards keep their
     own footer priority. */
  const harnessVisible = task.status === "dispatched";
  /* Elapsed time needs a real run start on this card's own authoritative detail.
     The bounded Snapshot alone carries none, and no card requests one. */
  const startedAtMs =
    task.status === "dispatched" &&
    detailForTask !== null &&
    detailForTask.status === "dispatched"
      ? detailForTask.run?.startedAtMs ?? null
      : null;
  const elapsed =
    startedAtMs !== null && Number.isFinite(startedAtMs)
      ? formatDuration(startedAtMs, detailForTask?.run?.endedAtMs ?? Date.now())
      : null;
  const workerName =
    task.claimedWorkerId === null
      ? null
      : worker
        ? workerLabel(worker)
        : shortId(task.claimedWorkerId);
  /* The visible chip may be shortened, but the full Worker identity (the whole
     ID when no display name exists) stays reachable in the accessible title. */
  const claimedWorkerId = task.claimedWorkerId;
  /* `workerLabel` always falls back to a short ID, so detect a real Admin-set
     display name directly instead of treating that fallback as one. */
  const hasDisplayName = worker !== undefined && (worker.name?.trim() ?? "") !== "";
  const workerTitle =
    workerName === null
      ? ""
      : `Worker ${
          hasDisplayName ? workerName : (claimedWorkerId ?? workerName)
        } — ${online ? "online" : "offline"}` +
        (task.slotId === null ? "" : ` · ${task.slotId}`);
  /* The parent's subtree summary sits under the title so a card states what it
     is before how it stands. A Worker claim stays on the bottom status line. */
  const summary =
    descendantCount > 0 ? (
      <span className="atlas-node-summary">
        {formatCount(descendantCount)} {descendantCount === 1 ? "subtask" : "subtasks"}
        {finishedDescendants > 0 ? ` · ${formatCount(finishedDescendants)} ended` : ""}
      </span>
    ) : null;
  const context =
    workerName === null ? null : (
      <span className="atlas-node-worker" title={workerTitle}>
        <span className="connection-dot" data-state={online ? "online" : "offline"} aria-hidden="true" />
        <span className="mono truncate">{workerName}</span>
      </span>
    );
  const accessibleParts = [`${title} — ${statusLabel}`];
  if (harnessVisible) {
    accessibleParts.push(
      harnessLabel === null ? "Executor unknown" : `${executorLabel} ${harnessLabel}`,
    );
  }
  if (elapsed !== null) {
    accessibleParts.push(`Elapsed ${elapsed}`);
  }
  if (footer !== null) {
    accessibleParts.push(footer.ariaText);
  }
  if (workerTitle !== "") {
    accessibleParts.push(workerTitle);
  }
  return (
    <div
      role="button" tabIndex={0} className="atlas-node" data-task-id={task.id}
      data-status={task.status}
      data-selected={selected} data-hovered={hovered} data-dragging={dragging} data-density={density}
      data-dimmed={dimmed ? "true" : undefined}
      aria-label={accessibleParts.join(" — ")}
      title={`${title} (${task.id})`}
      style={{ ...NODE_STYLE, left: x, top: y, cursor: dragging ? "grabbing" : "grab" }}
      onClick={() => onSelect(task.id)}
      onPointerEnter={() => onHover(task.id)}
      onPointerLeave={() => onHover(null)}
      onKeyDown={(event) => {
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          onSelect(task.id);
        }
      }}
    >
      <div className="atlas-node-title">{title}</div>
      {density === "compact" ? null : summary}
      {harnessVisible === false ? null : (
        <div className="atlas-node-harness">
          <span className="atlas-node-harness-label">{executorLabel}</span>
          {harnessLabel === null ? (
            <span className="atlas-node-harness-value" data-missing="true">
              Unknown
            </span>
          ) : (
            <span className="atlas-node-harness-value">{harnessLabel}</span>
          )}
        </div>
      )}
      {footer === null ? null : (
        <div
          className="atlas-node-footer"
          data-tone={footer.tone}
          data-live={footer.live ? "true" : undefined}
          data-labeled={footer.label === null ? undefined : "true"}
        >
          {footer.label === null ? null : (
            <span className="atlas-node-progress-label">{footer.label}</span>
          )}
          {/* The actual report owns its full content width: one line, or two only
              when the card has room for them. */}
          <span className="atlas-node-progress-text">{footer.text}</span>
        </div>
      )}
      {/* A labelled report earns the supplemental meter, directly under the
          report text it visualises. The counts and estimate above stay the
          authoritative statement; the meter never names a step. */}
      {meterSummary === null ? null : (
        <ProgressMeter summary={meterSummary} className="atlas-node-meter" />
      )}
      <div className="atlas-node-status">
        <TaskStatusBadge status={task.status} />
        {density === "regular" && context}
        {/* A visible label keeps elapsed distinct from the report's age. */}
        {elapsed === null ? null : (
          <span className="atlas-node-elapsed" title={`Elapsed ${elapsed}`}>
            <span className="atlas-node-elapsed-label">Elapsed </span>
            <span className="tabular">{elapsed}</span>
          </span>
        )}
      </div>
    </div>
  );
}
