/**
 * One Task card content block shared by the Topology canvas and the Worker
 * Slot swimlanes.
 *
 * It renders only what the shared presentation model selected: the 20px state
 * anchor with its compact status label, the assigned Worker or the
 * preference/Unclaimed fact, the two-line title, one single-line signal, a
 * segmented progress bar only when the Harness reported a plan, and the
 * executor glyph plus relative time.
 *
 * The component is inert: it draws no button, tab stop, hover, selection, or
 * pointer state. Each surface keeps its own interaction wrapper, so the
 * Topology drag/select contract and the Worker Slots read-only contract do not
 * change.
 */

import { ArrowRight, TriangleAlert } from "lucide-react";
import { memo } from "react";

import { TaskCardStatus } from "./StatusBadge";
import { HarnessGlyph, harnessName } from "./workers/WorkerInventory";
import { formatCount, TASK_STATUS_META } from "../format";
import type {
  TaskPresentation,
  TaskProgressPresentation,
} from "../model/taskPresentation";

export interface TaskCardContentProps {
  readonly presentation: TaskPresentation;
  /** The surrounding worker lane already names its claimant. */
  readonly inWorkerLane?: boolean;
  /** The live step frontier only animates while the Task is dispatched. */
  readonly animated?: boolean;
  /** Step index that just resolved, for a one-shot highlight. */
  readonly changedStepIndex?: number | null;
  /** The card is muted by an active filter; surface it in the header. */
  readonly muted?: boolean;
  /** A known Slot id, shown as one compact token (Worker Slots lanes only). */
  readonly slot?: string | null;
  /** Presentational distribution; the surface owns fonts and card height. */
  readonly density?: "compact" | "regular";
}

/** Facts for the interactive wrapper's accessible name, in reading order. */
export function taskCardAriaParts(
  presentation: TaskPresentation,
  extras: {
    readonly descendants?: number;
    readonly descendantFinished?: number;
    readonly dependencies?: number;
    readonly slotLabel?: string | null;
  } = {},
): string[] {
  const parts = [presentation.title, presentation.statusLabel];
  if (extras.descendants !== undefined && extras.descendants > 0) {
    parts.push(
      `${formatCount(extras.descendants)} ${
        extras.descendants === 1 ? "descendant" : "descendants"
      }`,
    );
  }
  if (
    extras.descendantFinished !== undefined &&
    extras.descendants !== undefined &&
    extras.descendants > 0
  ) {
    parts.push(`${formatCount(extras.descendantFinished)} finished`);
  }
  if (extras.dependencies !== undefined && extras.dependencies > 0) {
    parts.push(
      `${formatCount(extras.dependencies)} ${
        extras.dependencies === 1 ? "dependency" : "dependencies"
      }`,
    );
  }
  if (presentation.signal.ariaText !== presentation.statusLabel) {
    parts.push(presentation.signal.ariaText);
  }
  if (presentation.worker.kind === "assigned") {
    parts.push(presentation.worker.title);
  } else if (presentation.worker.kind === "preferred") {
    parts.push(`Preferred Worker ${presentation.worker.label}, not assigned`);
  } else if (!presentation.routingPending) {
    parts.push("Unclaimed");
  }
  if (extras.slotLabel) {
    parts.push(extras.slotLabel);
  }
  parts.push(`Updated ${presentation.relativeTime}`);
  return parts;
}

/** Slot display label for a Task's raw Slot id (`slot-2` → `Slot 2`). */
export function slotLabel(slotId: string | null): string | null {
  if (slotId === null) return null;
  return `Slot ${slotId.replace(/^slot-/, "")}`;
}

function ProgressSegments({
  progress,
  animated,
  changedStepIndex,
}: {
  readonly progress: TaskProgressPresentation;
  readonly animated: boolean;
  readonly changedStepIndex: number | null;
}) {
  if (progress.kind === "indeterminate") {
    return (
      <span
        className="task-card-progress-track"
        data-indeterminate="true"
        data-static={animated ? undefined : "true"}
        role="progressbar"
        aria-label="Reported progress"
        aria-valuetext={progress.ariaText}
      >
        <span className="task-card-progress-shimmer" aria-hidden="true" />
      </span>
    );
  }
  if (progress.kind === "empty") {
    return (
      <span
        className="task-card-steps"
        data-empty="true"
        role="progressbar"
        aria-label="Progress"
        aria-valuemin={0}
        aria-valuemax={0}
        aria-valuenow={0}
        aria-valuetext={progress.ariaText}
      />
    );
  }
  return (
    <span
      className="task-card-steps"
      role="progressbar"
      aria-label="Progress"
      aria-valuemin={0}
      aria-valuemax={progress.totalSteps}
      aria-valuenow={progress.resolvedSteps}
      aria-valuetext={progress.ariaText}
    >
      {progress.segments.map((state, index) => (
        <span
          key={index}
          className="task-card-step"
          data-static={animated ? undefined : "true"}
          data-changed={index === changedStepIndex ? "true" : undefined}
          data-state={state}
        />
      ))}
    </span>
  );
}

function workerText(presentation: TaskPresentation): string {
  const worker = presentation.worker;
  if (worker.kind === "assigned") return worker.label;
  if (worker.kind === "preferred") return `Pref ${worker.label}`;
  return "Unclaimed";
}

function workerDotState(presentation: TaskPresentation): "online" | "offline" | "unknown" {
  if (presentation.worker.online === null) return "unknown";
  return presentation.worker.online ? "online" : "offline";
}

function TaskCardContentView({
  presentation,
  inWorkerLane = false,
  animated = true,
  changedStepIndex = null,
  muted = false,
  slot = null,
  density = "regular",
}: TaskCardContentProps) {
  const { signal, progress, worker } = presentation;
  const hasProgress = progress.kind === "steps" || progress.kind === "indeterminate";
  const relativeTime = presentation.relativeTime;
  const statusMeta = TASK_STATUS_META[presentation.status];

  return (
    <div className="task-card-content" data-density={density} data-status={presentation.status}>
      <div className="task-card-head" data-status={presentation.status}>
        <TaskCardStatus status={presentation.status} className="task-card-status-anchor" />
        <span
          className="task-card-state"
          data-status={presentation.status}
          title={statusMeta.description}
        >
          {presentation.statusLabel}
        </span>
        {muted ? (
          <span className="task-card-muted" title="Muted by active filter">
            Muted
          </span>
        ) : null}
        {slot !== null ? (
          <span className="slot-task-chip" data-status={presentation.status}>
            {slot}
          </span>
        ) : null}
        {!inWorkerLane && !presentation.routingPending && <span
          className="task-card-worker"
          data-kind={worker.kind}
          data-online={worker.online === null ? undefined : worker.online ? "true" : "false"}
          title={worker.title}
        >
          {worker.kind === "assigned" ? (
            <span
              className="connection-dot"
              data-state={workerDotState(presentation)}
              aria-hidden="true"
            />
          ) : null}
          <span className="task-card-worker-name">{workerText(presentation)}</span>
          {worker.kind === "assigned" && worker.online === false ? (
            <span className="task-card-worker-state">offline</span>
          ) : null}
        </span>}
      </div>

      <div className="task-card-title" title={presentation.title}>
        {presentation.title}
      </div>

      <div className="task-card-progress-group">
        <div className="task-card-signal" data-tone={signal.tone} title={signal.ariaText}>
          {signal.tone === "missing-capability" && <TriangleAlert size={12} aria-hidden="true" />}
          <span>{signal.text}</span>
        </div>
        {hasProgress ? (
          <ProgressSegments
            progress={progress}
            animated={animated}
            changedStepIndex={changedStepIndex}
          />
        ) : null}
      </div>

      <div className="task-card-footer">
        <span className="task-card-meta">
          {presentation.executorKind !== null ? (
            <span
              className="task-card-harness"
              title={harnessName(presentation.executorKind)}
            >
              <HarnessGlyph kind={presentation.executorKind} />
              {harnessName(presentation.executorKind)}
            </span>
          ) : null}
          <span className="task-card-time tabular" title={`Updated ${relativeTime}`}>
            {relativeTime}
          </span>
          <ArrowRight size={12} className="slot-card-arrow" aria-hidden="true" />
        </span>
      </div>
    </div>
  );
}

export const TaskCardContent = memo(TaskCardContentView);
