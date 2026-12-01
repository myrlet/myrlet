/**
 * Board cards layer: places one `AtlasTaskNode` per laid-out Task.
 *
 * Iteration follows `layout.nodes`, so document order tracks the deterministic
 * layout rather than the Snapshot order. A non-null `filteredOutIds` is dim
 * mode: every card keeps its layout position and the non-matching ones render
 * muted (`data-filtered="out"`) rather than disappearing.
 */

import type { TaskRecord, WorkerRecord } from "../../api/types";
import { AtlasTaskNode } from "./AtlasTaskNode";
import type { AtlasDensity } from "./atlasViewport";
import type { AtlasNode, AtlasPosition } from "../workAtlasLayout";
import type { TaskWorkContext } from "../../model/taskContext";

interface AtlasCardLayerProps {
  readonly nodes: readonly AtlasNode[];
  readonly positions: ReadonlyMap<string, AtlasPosition>;
  readonly selectedTaskId: string | null;
  readonly selectedDetail: TaskRecord | null;
  readonly hoveredTaskId: string | null;
  readonly draggingTaskId: string | null;
  readonly dimmedIds: ReadonlySet<string> | null;
  /** Dim-mode filter: cards outside it stay in place, muted. Null in hide mode. */
  readonly filteredOutIds: ReadonlySet<string> | null;
  readonly workerByWorkerId: ReadonlyMap<string, WorkerRecord>;
  readonly taskTitles: ReadonlyMap<string, string>;
  readonly taskContextById: ReadonlyMap<string, TaskWorkContext>;
  readonly density: AtlasDensity;
  readonly onHover: (taskId: string | null) => void;
  readonly onSelectTask: (taskId: string) => void;
}

export function AtlasCardLayer({
  nodes,
  positions,
  selectedTaskId,
  selectedDetail,
  hoveredTaskId,
  draggingTaskId,
  dimmedIds,
  filteredOutIds,
  workerByWorkerId,
  taskTitles,
  taskContextById,
  density,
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
            taskDetail={task.id === selectedTaskId ? selectedDetail : null}
            selected={task.id === selectedTaskId} hovered={task.id === hoveredTaskId}
            dragging={task.id === draggingTaskId} density={density}
            /* A filtered-out card is muted by the filter, not doubled up with
               the selection-focus dimming. */
            dimmed={
              filteredOutIds === null &&
              dimmedIds !== null &&
              !dimmedIds.has(task.id)
            }
            filteredOut={filteredOutIds !== null && filteredOutIds.has(task.id)}
            worker={task.claimedWorkerId ? workerByWorkerId.get(task.claimedWorkerId) : undefined}
            taskTitles={taskTitles}
            taskContext={taskContextById.get(task.id) ?? null}
            onHover={onHover} onSelect={onSelectTask}
          />
        );
      })}
    </>
  );
}
