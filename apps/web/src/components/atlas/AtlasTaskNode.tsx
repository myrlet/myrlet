/** Task cards retain their footprint during selection and detail reads. */

import { memo, useMemo } from "react";

import { TaskCard, taskCardAriaParts } from "../TaskCard";
import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { formatCount, slotLabel } from "../../format";
import { isLiveState } from "../../model/taskState";
import { useTaskCardFacts, useTaskPresentation } from "../../state/TaskCardFacts";

import { NODE_WIDTH, nodeHeightFor } from "../workAtlasLayout";
import type { TileSize } from "./tiledLayout";
import type { AtlasDensity } from "./atlasViewport";

interface AtlasTaskNodeProps {
  readonly tileSize?: TileSize;
  readonly summaryOnly?: boolean;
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
  readonly onZoom?: (id: string, x: number, y: number) => void;
  readonly onFit?: () => void;
  readonly onHover: (taskId: string | null) => void;
  readonly onSelect: (taskId: string) => void;
}

/**
 * The card is the shared content block inside a surface-owned wrapper. The
 * wrapper keeps pointer capture, position, transform, focus, and selection
 * semantics; every visible fact comes from the shared presentation model.
 */
function AtlasTaskNodeView(props: AtlasTaskNodeProps) {
  const {
    task,
    x,
    y,
    cardWidth,
    cardHeight: cardHeightProp,
    selected,
    hovered,
    dragging,
    dimmed,
    filteredOut = false,
    density,
    worker,
    relatedToSelection = false,
    onHover,
    onSelect,
  } = props;

  const resolvedWidth = cardWidth ?? NODE_WIDTH;
  const cardHeight = cardHeightProp ?? nodeHeightFor(task);
  const presentation = useTaskPresentation(task, worker);
  const { observeCard } = useTaskCardFacts();
  // Crossing the reading threshold changes demand even without an intersection change.
  const expanded = density === "expanded" && !filteredOut;
  const observe = useMemo(() => expanded ? (node: HTMLElement | null) => observeCard?.(node) : observeCard,
    [expanded, observeCard]);
  const slot = slotLabel(task.slotId);
  const claimedWorkerOffline =
    isLiveState(task) && task.claimedWorkerId !== null && presentation.worker.online === false;

  // Subtree counts cover executions only: an execution counts itself, a group does not.
  const execution = task.kind === "execution";
  const descendantCount = Math.max(0, task.subtree.total - (execution ? 1 : 0));
  const descendantFinished = Math.max(
    0,
    task.subtree.finished - (execution && task.status === "finished" ? 1 : 0),
  );
  const dependencyCount = task.dependencies.length;
  const accessibleParts = taskCardAriaParts(presentation, {
    descendants: descendantCount,
    descendantFinished,
    dependencies: dependencyCount,
    slotLabel: slot,
  });

  const commonProps = {
    "data-related": relatedToSelection || undefined,
    className: "atlas-node flex flex-col overflow-hidden rounded-card bg-card text-ink",
    "data-task-id": task.id,
    "data-status": task.status,
    "data-kind": task.kind,

    "data-worker-offline": claimedWorkerOffline ? "true" : undefined,
    "data-archived": presentation.archived ? "true" : undefined,
    "data-selected": selected,

    "data-hovered": hovered,
    "data-dragging": dragging,
    "data-density": density,
    "data-roomy": props.tileSize === "large" || undefined,
    "data-dimmed": dimmed ? "true" : undefined,
    "data-filtered": filteredOut ? "out" : undefined,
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
    onPointerEnter: (event: React.PointerEvent) => {
      if (!filteredOut && event.pointerType !== "touch") onHover(task.id);
    },
    onPointerLeave: () => onHover(null),
  };

  return (
    <div {...commonProps} ref={execution ? observe : undefined} inert={filteredOut || undefined}>
      <button
        type="button"
        className="triage-open"
        disabled={filteredOut}
        aria-label={accessibleParts.join(" — ")}
        aria-pressed={selected}
      />
      <TaskCard tileSize={props.tileSize} presentation={presentation} summaryOnly={props.summaryOnly} density={density}
        zoomed={!!props.onFit}
        onZoom={props.onFit ?? (props.onZoom ? () => props.onZoom?.(task.id, x + resolvedWidth / 2, y + cardHeight / 2) : undefined)} />
      {relatedToSelection ? <span className="visually-hidden">Related to the selected Task</span> : null}
      {task.kind === "execution" && task.status === "cancelled" ? (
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
