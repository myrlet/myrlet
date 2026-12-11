/**
 * Board cards layer: places one `AtlasTaskNode` per laid-out Task.
 *
 * Iteration follows `layout.nodes`, so document order tracks the deterministic
 * layout rather than the Snapshot order. The card layer is Snapshot-only: the
 * selected Task's Detail is owned by the Inspector and is never passed down, so
 * selecting a Task cannot change card content or footprint. A non-null
 * `filteredOutIds` is dim mode: every card keeps its layout position and the
 * non-matching ones render muted (`data-filtered="out"`) rather than
 * disappearing.
 */

import type { WorkerRecord } from "../../api/types";
import { AtlasTaskNode } from "./AtlasTaskNode";
import { projectedCardHeight } from "./atlasProjection";
import type { AtlasCardMetrics } from "./atlasProjection";
import type { AtlasDensity } from "./atlasViewport";
import type { AtlasNode, AtlasPosition } from "../workAtlasLayout";

interface AtlasCardLayerProps {
  readonly nodes: readonly AtlasNode[];
  readonly positions: ReadonlyMap<string, AtlasPosition>;
  readonly selectedTaskId: string | null;
  readonly hoveredTaskId: string | null;
  readonly draggingTaskId: string | null;
  /** Dim-mode filter: cards outside it stay in place, muted. Null in hide mode. */
  readonly filteredOutIds: ReadonlySet<string> | null;
  readonly workerByWorkerId: ReadonlyMap<string, WorkerRecord>;
  /** The selected Task's one-hop related ids from the global Snapshot. */
  readonly relationTaskIds: ReadonlySet<string>;
  readonly focusedTaskId: string | null;
  readonly density: AtlasDensity;
  readonly cardMetrics?: AtlasCardMetrics;
  /** Hide the Space token while every card belongs to the same Space. */
  readonly showSpaceToken?: boolean;
  readonly onHover: (taskId: string | null) => void;
  readonly onSelectTask: (taskId: string) => void;
}

export function AtlasCardLayer({
  nodes,
  positions,
  selectedTaskId,
  hoveredTaskId,
  draggingTaskId,
  filteredOutIds,
  workerByWorkerId,
  relationTaskIds,
  focusedTaskId,
  density,
  cardMetrics,
  showSpaceToken = true,
  onHover,
  onSelectTask,
}: AtlasCardLayerProps) {
  return (
    <>
      {nodes.map((node) => {
        const { task } = node;
        const position = positions.get(task.id) ?? node;
        return (
          <AtlasTaskNode
            key={task.id} task={task} x={position.x} y={position.y}
            cardWidth={cardMetrics?.width}
            cardHeight={cardMetrics ? projectedCardHeight(task.status, cardMetrics) : undefined}
            selected={task.id === selectedTaskId} hovered={task.id === hoveredTaskId}
            dragging={task.id === draggingTaskId} density={density}
            /* A filtered-out card is muted by the filter, not doubled up with
               the selection-focus dimming. */
            dimmed={
              filteredOutIds === null &&
              focusedTaskId !== null &&
              !relationTaskIds.has(task.id)
            }
            relatedToSelection={
              focusedTaskId !== null && task.id !== focusedTaskId && relationTaskIds.has(task.id)
            }
            filteredOut={filteredOutIds !== null && filteredOutIds.has(task.id)}
            worker={task.claimedWorkerId ? workerByWorkerId.get(task.claimedWorkerId) : undefined}
            showSpace={showSpaceToken}
            onHover={onHover} onSelect={onSelectTask}
          />
        );
      })}
    </>
  );
}
