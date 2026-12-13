/** Position the visible layout nodes. Muted cards retain their layout slots. */

import type { WorkerRecord } from "../../api/types";
import { AtlasTaskNode } from "./AtlasTaskNode";
import { projectedCardHeight } from "./atlasProjection";
import type { AtlasCardMetrics } from "./atlasProjection";
import type { AtlasDensity } from "./atlasViewport";
import type { AtlasNode, AtlasPosition } from "../workAtlasLayout";

interface AtlasCardLayerProps {
  readonly summaryOnly: boolean;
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
  readonly onHover: (taskId: string | null) => void;
  readonly onSelectTask: (taskId: string) => void;
}

export function AtlasCardLayer({
  nodes,
  summaryOnly,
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
            summaryOnly={summaryOnly}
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
            onHover={onHover} onSelect={onSelectTask}
          />
        );
      })}
    </>
  );
}
