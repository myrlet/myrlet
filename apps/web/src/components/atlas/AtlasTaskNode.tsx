/** Snapshot-only Task cards retain their footprint during selection and detail reads. */

import { ArrowRight } from "lucide-react";
import { memo, useEffect, useRef, useState } from "react";

import { TaskCardContent, slotLabel, taskCardAriaParts } from "../TaskCardContent";
import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { formatCount } from "../../format";
import { useTaskCardFacts } from "../../state/TaskCardFacts";
import { selectTaskPresentation } from "../../model/taskPresentation";
import { NODE_WIDTH, nodeHeightFor } from "../workAtlasLayout";
import type { AtlasDensity } from "./atlasViewport";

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
  /** This card is directly related to the selected Task (arrow title only). */
  readonly relatedToSelection?: boolean;
  /** False while every Task belongs to one Space, so cards omit the token. */
  readonly showSpace?: boolean;
  readonly onHover: (taskId: string | null) => void;
  readonly onSelect: (taskId: string) => void;
}

/**
 * The card is the shared content block inside a surface-owned wrapper. The
 * wrapper keeps pointer capture, position, transform, focus, and selection
 * semantics; every visible fact comes from the shared presentation model.
 * Finished and Cancelled keep their distinct half-height terminal capsule.
 */
function AtlasTaskNodeView(props: AtlasTaskNodeProps) {
  const {
    task, x, y, cardWidth, cardHeight: cardHeightProp, selected, hovered, dragging,
    dimmed, filteredOut = false, density, worker, relatedToSelection = false,
    showSpace = true, onHover, onSelect,
  } = props;

  const resolvedWidth = cardWidth ?? NODE_WIDTH;
  const cardHeight = cardHeightProp ?? nodeHeightFor(task.status);
  const context = useTaskCardFacts();
  const presentation = selectTaskPresentation(task, context.workers.length || !worker ? context : { ...context, workers: [worker], workerById: new Map([[worker.workerId, worker]]) });
  const slot = slotLabel(task.slotId);
  const workerOfflineDispatched =
    task.status === "dispatched" &&
    task.claimedWorkerId !== null &&
    presentation.worker.online === false;

  /* One-shot highlight on the step that just resolved; purely presentational. */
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

  const descendantCount = Math.max(0, task.subtree.total - 1);
  const descendantFinished = Math.max(
    0,
    task.subtree.finished - (task.status === "finished" ? 1 : 0),
  );
  const dependencyCount = task.dependencies.length;
  const accessibleParts = taskCardAriaParts(presentation, {
    descendants: descendantCount,
    descendantFinished,
    dependencies: dependencyCount,
    slotLabel: slot,
  });

  const commonProps = {
    role: "button" as const,
    tabIndex: filteredOut ? -1 : 0,
    className: "atlas-node",
    "data-task-id": task.id,
    "data-status": task.status,
    "data-compact-card":
      task.status === "finished" || task.status === "cancelled" ? "true" : undefined,
    "data-worker-offline": workerOfflineDispatched ? "true" : undefined,
    "data-archived": presentation.archived ? "true" : undefined,
    "data-selected": selected,
    "data-hovered": hovered,
    "data-dragging": dragging,
    "data-density": density,
    "data-dimmed": dimmed ? "true" : undefined,
    "data-filtered": filteredOut ? "out" : undefined,
    "aria-label": accessibleParts.join(" — "),
    title:
      task.status === "cancelled"
        ? `${presentation.title} (${task.id}) — ${presentation.signal.ariaText}`
        : `${presentation.title} (${task.id})`,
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

  return (
    <div {...commonProps}>
      <TaskCardContent
        presentation={presentation}
        showSpace={showSpace}
        density={density === "compact" ? "compact" : "regular"}
        animated={!workerOfflineDispatched}
        changedStepIndex={changedStepIndex}
        muted={filteredOut}
      />
      <span className="atlas-node-arrow" aria-hidden="true">
        <ArrowRight size={13} strokeWidth={1.75} />
      </span>
      {relatedToSelection ? (
        <span className="visually-hidden">Related to the selected Task</span>
      ) : null}
      {task.status === "cancelled" ? (
        <span className="atlas-cancel-label visually-hidden">
          {task.cancelState === "uncertain" ? "Uncertain" : "Cancelled"}
        </span>
      ) : null}
      {descendantCount > 0 ? (
        <span className="visually-hidden">
          {formatCount(descendantFinished)} of {formatCount(descendantCount)} subtasks finished
        </span>
      ) : null}
    </div>
  );
}

export const AtlasTaskNode = memo(AtlasTaskNodeView);
