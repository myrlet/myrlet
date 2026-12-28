import { useMemo } from "react";
import type { SnapshotTaskSummary } from "../../api/types";
import type { TaskGraphViewProps } from "../TaskGraphView";
import { placementPriority } from "../spatialLayout";
import { NODE_HEIGHT, NODE_HEIGHT_COMPACT, NODE_WIDTH } from "../workAtlasLayout";
import type { AtlasOffsets } from "./atlasOffsets";
import { projectSpatialFrames } from "./atlasProjection";
import type { AtlasViewportSize } from "./atlasViewport";
import { tileBounds } from "./tiledLayout";
import { useSpatialModel } from "./useSpatialModel";

const DEFAULT_METRICS = { width: NODE_WIDTH, compactHeight: NODE_HEIGHT_COMPACT, standardHeight: NODE_HEIGHT };
const NO_TASKS: readonly SnapshotTaskSummary[] = [];

/** Project the whole layout, not just the cards inside the current camera. */
export function useAtlasLayout(
  { tasks, allTasks, filterActive, workers }: TaskGraphViewProps,
  { offsets, collapsedGroups, expandedEnded, arrangement, tiled, viewport, layoutSize }: {
    offsets: AtlasOffsets;
    collapsedGroups: ReadonlySet<string>;
    expandedEnded: ReadonlySet<string>;
    arrangement: number;
    tiled: boolean;
    viewport: AtlasViewportSize;
    layoutSize: AtlasViewportSize | null;
  },
) {
  /* A zero-result filter must be zero everywhere. Supplemental relationship
     context is only useful once there is at least one matching Task. The full
     in-scope set is always laid out, so a filter mutes cards in place instead
     of moving them. */
  const zeroMatch = filterActive && tasks.length === 0;
  const layoutTasks = zeroMatch ? NO_TASKS : allTasks;
  const model = useSpatialModel(
    layoutTasks,
    workers,
    offsets,
    collapsedGroups,
    tiled && viewport.width ? viewport : layoutSize,
    expandedEnded,
    arrangement,
    tiled,
  );
  const { spatial, positions } = model;

  const metrics = spatial.metrics ?? DEFAULT_METRICS;
  const dynamicFrames = useMemo(
    () => spatial.metrics ? spatial : projectSpatialFrames(
      spatial.groups,
      spatial.standalone,
      spatial.standaloneZone,
      positions,
      metrics,
    ),
    [spatial, positions, metrics],
  );

  // Frame exactly what the operator sees, including titles and edge gutters.
  const bounds = useMemo(() => {
    if (spatial.metrics) return tileBounds(positions, spatial.metrics);
    const frames = dynamicFrames.standaloneZone
      ? [...dynamicFrames.groups, dynamicFrames.standaloneZone] : dynamicFrames.groups;
    if (!frames.length) return null;
    const minX = Math.min(...frames.map(frame => frame.x));
    const minY = Math.min(...frames.map(frame => frame.y));
    const maxX = Math.max(...frames.map(frame => frame.x + frame.width));
    const maxY = Math.max(...frames.map(frame => frame.y + frame.height));
    return { minX, minY, width: maxX - minX, height: maxY - minY };
  }, [dynamicFrames, positions, spatial.metrics]);

  // Keep the highest-priority visible match in frame when the atlas is too
  // large to read at Fit. Tiles already size their cards to the viewport.
  const focusPosition = useMemo(() => {
    if (tiled) return;
    let best = Infinity;
    let focus;
    for (const task of tasks) {
      const priority = placementPriority(task);
      const position = positions.get(task.id);
      if (!position || priority > best) continue;
      if (priority === best && focus && (position.y > focus.y || (position.y === focus.y && position.x >= focus.x))) continue;
      best = priority;
      focus = position;
    }
    return focus;
  }, [tasks, positions, tiled]);
  const matchingIds = useMemo(() => new Set(tasks.map((task) => task.id)), [tasks]);
  const filteredOutIds = useMemo(
    () => filterActive
      ? new Set(layoutTasks.filter((task) => !matchingIds.has(task.id)).map((task) => task.id))
      : null,
    [filterActive, layoutTasks, matchingIds],
  );
  return { model, layoutTasks, metrics, dynamicFrames, bounds, focusPosition, filteredOutIds };
}
