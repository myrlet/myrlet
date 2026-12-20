/** Position the visible layout nodes. Muted cards retain their layout slots. */

import { memo } from "react";

import type { WorkerRecord } from "../../api/types";
import { AtlasTaskNode } from "./AtlasTaskNode";
import { cardWidthFor, projectedCardHeight } from "./atlasProjection";
import type { AtlasCardMetrics } from "./atlasProjection";
import type { TileSize } from "./tiledLayout";
import type { AtlasDensity } from "./atlasViewport";
import type { AtlasNode, AtlasPosition } from "../workAtlasLayout";

interface AtlasCardLayerProps {
  readonly tileSize?: TileSize;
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
  readonly onZoom: (id: string, x: number, y: number) => void;
  readonly zoomedId: string | null;
  readonly onFit: () => void;
  readonly onHover: (taskId: string | null) => void;
  readonly onSelectTask: (taskId: string) => void;
}

export function AtlasCardLayerView({
  nodes,
  tileSize,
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
  onZoom,
  zoomedId,
  onFit,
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
            tileSize={tileSize}
            summaryOnly={summaryOnly}
            key={task.id} task={task} x={position.x} y={position.y}
            cardWidth={cardMetrics && cardWidthFor(cardMetrics, task.id)}
            cardHeight={cardMetrics ? projectedCardHeight(task, cardMetrics) : undefined}
            selected={task.id === selectedTaskId} hovered={task.id === hoveredTaskId}
            dragging={task.id === draggingTaskId} density={density}
            /* A filtered-out card is muted by the filter, not doubled up with
               the selection-focus dimming. */
            dimmed={
              (!cardMetrics || relationTaskIds.size > 1 || selectedTaskId !== null) &&
              filteredOutIds === null &&
              zoomedId !== task.id &&
              focusedTaskId !== null &&
              !relationTaskIds.has(task.id)
            }
            relatedToSelection={
              focusedTaskId !== null && task.id !== focusedTaskId && relationTaskIds.has(task.id)
            }
            filteredOut={filteredOutIds !== null && filteredOutIds.has(task.id)}
            worker={task.claimedWorkerId ? workerByWorkerId.get(task.claimedWorkerId) : undefined}
            onFit={zoomedId === task.id ? onFit : undefined}
            onZoom={onZoom} onHover={onHover} onSelect={onSelectTask}
          />
        );
      })}
    </>
  );
}

export const AtlasCardLayer = memo(AtlasCardLayerView);
