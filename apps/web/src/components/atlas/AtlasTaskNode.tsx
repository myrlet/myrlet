/** Task cards retain their footprint during selection and detail reads. */

import { mixedPreview } from "./blockerSample";
import { memo, useMemo } from "react";

import { ZoomIn, ZoomOut } from "lucide-react";
import { Tooltip } from "../../shared/ui/Tooltip";
import { CardPullRequests } from "../CardOutputs";
import { TaskCardStatus, TaskStatusIcon } from "../StatusBadge";
import { CardCopy, PriorityMark, TaskCard, taskCardAriaParts } from "../TaskCard";
import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { formatCount, slotLabel } from "../../format";
import { taskSalience } from "../../model/taskSalience";
import { isLiveState } from "../../model/taskState";
import { useCardFactsSelector, useObserveCard, useTaskCardFact, useTaskPresentation } from "../../state/TaskCardFacts";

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
  const cardHeight = cardHeightProp ?? nodeHeightFor(task.status);
  const base = useTaskPresentation(task, worker);
  const observeCard = useObserveCard();
  const facts = useTaskCardFact(task.id);
  const inboxSummaryByTask = useCardFactsSelector((s) => s.inboxSummaryByTask);
  const presentation = mixedPreview(base, density === "expanded" ? 4 : 2, inboxSummaryByTask);
  // Crossing the reading threshold changes demand even without an intersection change.
  const expanded = density === "expanded" && !filteredOut;
  const observe = useMemo(() => expanded ? (node: HTMLElement | null) => observeCard?.(node) : observeCard,
    [expanded, observeCard]);
  const slot = slotLabel(task.slotId);
  const claimedWorkerOffline =
    isLiveState(task) && task.claimedWorkerId !== null && presentation.worker.online === false;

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

  const finished = task.status === "finished";
  const failed = facts?.failed && facts.updatedAtMs >= task.updatedAtMs;
  const Zoom = props.onFit ? ZoomOut : ZoomIn;
  const zoom = props.onFit ?? (props.onZoom ? () => props.onZoom?.(task.id, x + resolvedWidth / 2, y + cardHeight / 2) : undefined);
  if (failed) accessibleParts.push("Failed run");
  if (finished) {
    const { duration, progress, activeTime } = presentation;
    if (duration) accessibleParts.push(duration);
    if (activeTime !== "—" && activeTime !== duration) accessibleParts.push(`${activeTime} active`);
    if (progress.knownSteps) accessibleParts.push(`${progress.completedSteps}/${progress.knownSteps} steps`);
  }
  const open = (
    <button type="button" className="triage-open" disabled={filteredOut}
      aria-label={accessibleParts.join(" — ")} aria-pressed={selected} />
  );
  const commonProps = {
    "data-salience": taskSalience(task.status),
    "data-related": relatedToSelection || undefined,
    className: "atlas-node",
    "data-task-id": task.id,
    "data-status": task.status,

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
    <div {...commonProps} ref={observe} inert={filteredOut || undefined}>
      {props.summaryOnly && cardHeightProp === undefined ? <>
        {open}
        <div className="atlas-summary">
          <TaskCardStatus state={task.status} stale={presentation.signal.tone === "stale"} />
          <span className="triage-title" title={presentation.title}>{presentation.title}</span>
        </div>
      </> : finished ? <>
        <Tooltip label={<span className="atlas-outcome-tip">{accessibleParts.join(" · ")}</span>}>{open}</Tooltip>
        <div className="atlas-outcome-title">
          <span className="task-card-status" data-status={task.status}>
            <TaskStatusIcon status={task.status} size={16} label={presentation.statusLabel} />
            <span aria-hidden="true">{presentation.statusLabel}</span>
          </span>
          <span className="triage-title"><PriorityMark priority={presentation.priority} />{presentation.title}</span>
        </div>
        <div className="triage-footer atlas-outcome-footer">
          <CardCopy id={task.id} handle={presentation.handle} />
          {failed && <span className="atlas-failed-run">Failed run</span>}
          <CardPullRequests links={presentation.links} limit={1} />
          <span className="atlas-outcome-time" title={presentation.relativeTime}>
            <span className="age-long">{presentation.relativeTime}</span>
            <span className="age-short">{presentation.relativeTime.replace(/ ago$/, "").replace("just now", "now")}</span>
          </span>
          {zoom && <button type="button" className="atlas-outcome-zoom" aria-label={props.onFit ? "Fit overview" : `Zoom to ${presentation.title}`}
            onPointerDown={event => event.stopPropagation()}
            onClick={event => { event.stopPropagation(); zoom(); }}><Zoom size={16} aria-hidden /></button>}
        </div>
      </> : <>
        {open}
        <TaskCard tileSize={props.tileSize} presentation={presentation} summaryOnly={props.summaryOnly} density={density}
          zoomed={!!props.onFit} onZoom={zoom} />
      </>}
      {relatedToSelection ? <span className="visually-hidden">Related to the selected Task</span> : null}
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
