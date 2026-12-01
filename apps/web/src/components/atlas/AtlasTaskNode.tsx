/**
 * One Board card: a fixed three-layer skeleton.
 *
 * Every card states exactly three things, in the same places, so scanning the
 * board never jumps:
 *
 * 1. identity — the Task title (at most two lines) and a compact descendant
 *    badge when the Task owns a subtree;
 * 2. one bounded line of the core signal for its state (a Harness Progress
 *    report and meter for a dispatched claim, the blocking count while held,
 *    the slot wait while queued, the final counts when handling ended, the
 *    cancellation answer plus counts when cancelled);
 * 3. the labelled status badge and the claim identity with the last Hub write.
 *
 * The card never invents a count, an estimate, a cancel answer, or a Result.
 * Only an authoritative detail record for this card's own Task may confirm a
 * cancellation or a Result. The Harness kind itself belongs to the Inspector,
 * not the card. In dim mode the card stays in its layout position but renders
 * muted and never takes pointer events.
 */

import { shortId } from "../../model/shortId";
import { isWorkerOnline, workerLabel } from "../../model/workerPresence";
import type { ProgressSummary, SnapshotTaskSummary, TaskRecord, WorkerRecord } from "../../api/types";
import {
  CANCEL_STATE_LABELS,
  TASK_STATUS_META,
  formatCount,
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
  /** Dim-mode filter: this card does not match, so it stays in place, muted. */
  readonly filteredOut?: boolean;
  readonly density: AtlasDensity;
  readonly worker: WorkerRecord | undefined;
  /** Authoritative detail, used only when it is this card's own Task. */
  readonly taskDetail?: TaskRecord | null;
  readonly onHover: (taskId: string | null) => void;
  readonly onSelect: (taskId: string) => void;
}

const NODE_STYLE = { width: NODE_WIDTH, height: NODE_HEIGHT } as const;

/** Which fact the one core-signal line states; drives tone styling only. */
type SignalTone = "progress" | "missing" | "held" | "queued" | "finished" | "cancel" | "result";

interface SignalFact {
  readonly text: string;
  /** Bounded accessible wording; never the whole report. */
  readonly ariaText: string;
  readonly tone: SignalTone;
  /** Only a dispatched claim with a real report draws the supplemental meter. */
  readonly meter: ProgressSummary | null;
}

/** `resolved/total · pct% · estimate left`, exactly as the Harness reported it. */
function progressText(summary: ProgressSummary): string {
  const parts = [formatProgressCounts(summary)];
  if (summary.percentage !== null) {
    parts.push(`${summary.percentage}%`);
  }
  if (summary.estimatedRemainingMs !== null) {
    parts.push(`${formatEstimate(summary.estimatedRemainingMs)} left`);
  }
  return parts.join(" · ");
}

function signalFact(
  task: SnapshotTaskSummary,
  taskDetail: TaskRecord | null | undefined,
): SignalFact {
  const detail = taskDetail && taskDetail.id === task.id ? taskDetail : null;

  switch (task.status) {
    case "held": {
      const blockedCount = task.blockedBy.length;
      const label = TASK_STATUS_META.held.label;
      const text =
        blockedCount === 0
          ? `${label} · ready to run`
          : `${label} · waiting on ${formatCount(blockedCount)} ${
              blockedCount === 1 ? "task" : "tasks"
            }`;
      return { text, ariaText: text, tone: "held", meter: null };
    }
    case "queued": {
      const text = `${TASK_STATUS_META.queued.label} · waiting for a slot`;
      return { text, ariaText: text, tone: "queued", meter: null };
    }
    case "dispatched": {
      const summary = task.progressSummary;
      if (summary === null) {
        return {
          text: "No progress reported",
          ariaText: "No progress reported",
          tone: "missing",
          meter: null,
        };
      }
      const text = progressText(summary);
      return {
        text,
        ariaText: `Progress reported ${text}`,
        tone: "progress",
        meter: summary,
      };
    }
    case "finished": {
      // A verified Result outranks a stale report, exactly as before.
      if (
        detail !== null &&
        ((detail.resultMarkdown !== null && detail.resultMarkdown !== "") ||
          detail.resultSha256 !== null ||
          detail.resultRecordedAtMs !== null)
      ) {
        return { text: "Result available", ariaText: "Result available", tone: "result", meter: null };
      }
      const summary = task.progressSummary;
      if (summary !== null) {
        const text =
          summary.estimatedRemainingMs === null
            ? `${formatProgressCounts(summary)} done`
            : `${formatProgressCounts(summary)} done · ${formatEstimate(
                summary.estimatedRemainingMs,
              )}`;
        return { text, ariaText: `Progress reported ${formatProgressCounts(summary)} done`, tone: "finished", meter: null };
      }
      return { text: "Handling ended", ariaText: "Handling ended", tone: "finished", meter: null };
    }
    case "cancelled": {
      // Without a confirmed answer the status itself is still a fact; the
      // counts come from the same summary the List shows, `—` when unreported.
      const cancelState = detail?.cancelState ?? task.cancelState;
      const label =
        cancelState !== null && cancelState !== undefined
          ? CANCEL_STATE_LABELS[cancelState]
          : TASK_STATUS_META.cancelled.label;
      const text = `${label} · ${formatProgressCounts(task.progressSummary)}`;
      return { text, ariaText: text, tone: "cancel", meter: null };
    }
  }
}

export function AtlasTaskNode(props: AtlasTaskNodeProps) {
  const {
    task, x, y, selected, hovered, dragging, dimmed, filteredOut = false, density, worker,
    taskDetail, onHover, onSelect,
  } = props;
  const online = isWorkerOnline(worker);
  const title = task.title || task.id;
  const statusLabel = TASK_STATUS_META[task.status].label;
  const descendantCount = Math.max(0, task.subtree.total - 1);
  const detailForTask = taskDetail && taskDetail.id === task.id ? taskDetail : null;
  const signal = signalFact(task, detailForTask);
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

  const accessibleParts = [`${title} — ${statusLabel}`];
  if (descendantCount > 0) {
    accessibleParts.push(
      `${formatCount(descendantCount)} ${descendantCount === 1 ? "descendant" : "descendants"}`,
    );
  }
  accessibleParts.push(signal.ariaText);
  if (workerTitle !== "") {
    accessibleParts.push(workerTitle);
  }
  accessibleParts.push(`Updated ${updatedText}`);

  return (
    <div
      /* A filtered-out card is a read-only preview: it stays focusable no card
         can tab into and no press can select while the filter is active. */
      role="button" tabIndex={filteredOut ? -1 : 0} className="atlas-node" data-task-id={task.id}
      data-status={task.status}
      data-selected={selected} data-hovered={hovered} data-dragging={dragging} data-density={density}
      data-dimmed={dimmed ? "true" : undefined}
      data-filtered={filteredOut ? "out" : undefined}
      aria-label={accessibleParts.join(" — ")}
      title={`${title} (${task.id})`}
      style={{ ...NODE_STYLE, left: x, top: y, cursor: dragging ? "grabbing" : "grab" }}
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
      {/* Layer 1 — identity: title plus the subtree badge. */}
      <div className="atlas-node-head">
        <div className="atlas-node-title" title={title}>{title}</div>
        {descendantCount === 0 ? null : (
          <span
            className="atlas-node-descendants"
            title={`${formatCount(descendantCount)} ${
              descendantCount === 1 ? "descendant Task" : "descendant Tasks"
            }`}
          >
            <span aria-hidden="true">⑂</span>
            <span className="tabular">{formatCount(descendantCount)}</span>
          </span>
        )}
      </div>

      {/* Layer 2 — exactly one line of the core signal for this state. */}
      <div className="atlas-node-signal" data-tone={signal.tone}>
        {signal.meter === null ? null : (
          <ProgressMeter summary={signal.meter} className="atlas-node-meter" />
        )}
        <span className="atlas-node-signal-text">{signal.text}</span>
      </div>

      {/* Layer 3 — honest status plus claim identity and the last Hub write. */}
      <div className="atlas-node-status">
        <TaskStatusBadge status={task.status} />
        <span className="atlas-node-meta" title={metaTitle}>
          {workerName === null ? null : (
            <>
              <span className="atlas-node-meta-bullet" aria-hidden="true">•</span>
              <span className="atlas-node-meta-worker mono">{workerName}</span>
              <span className="atlas-node-meta-sep" aria-hidden="true">·</span>
            </>
          )}
          <span className="atlas-node-meta-time tabular">{updatedText}</span>
        </span>
      </div>
    </div>
  );
}
