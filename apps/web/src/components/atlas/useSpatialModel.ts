/**
 * Spatial canvas derived data: three-zone layout, positions, edges, groups.
 *
 * Memoized from the Task set, the collapsed groups, and the persisted card
 * offsets, so pan/zoom and hover never rebuild the layout.
 */

import { useMemo } from "react";

import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { buildSpatialLayout, computeSpatialEdges } from "../spatialLayout";
import type { SpatialLayout } from "../spatialLayout";
import type { AtlasEdge, AtlasPosition } from "../workAtlasLayout";
import { atlasBounds } from "./atlasViewport";
import type { AtlasOffsets } from "./atlasOffsets";
import type { AtlasFramingBounds } from "../workAtlasLayout";

export interface SpatialModel {
  readonly spatial: SpatialLayout;
  readonly positions: ReadonlyMap<string, AtlasPosition>;
  readonly edges: readonly AtlasEdge[];
  readonly workerById: ReadonlyMap<string, WorkerRecord>;
  readonly bounds: AtlasFramingBounds | null;
}

export function useSpatialModel(
  tasks: readonly SnapshotTaskSummary[],
  workers: readonly WorkerRecord[],
  offsets: AtlasOffsets,
  collapsedGroups: ReadonlySet<string>,
): SpatialModel {
  const spatial = useMemo(
    () => buildSpatialLayout(tasks, collapsedGroups),
    [tasks, collapsedGroups],
  );

  const workerById = useMemo(() => {
    const map = new Map<string, WorkerRecord>();
    for (const worker of workers) map.set(worker.workerId, worker);
    return map;
  }, [workers]);

  /* A dragged card moves its own position; a collapsed group moves only the
     summary card that stands for its root, so children stay hidden. */
  const positions = useMemo(() => {
    const map = new Map<string, AtlasPosition>();
    for (const node of spatial.nodes) {
      const offset = offsets[node.task.id];
      map.set(node.task.id, { x: node.x + (offset?.x ?? 0), y: node.y + (offset?.y ?? 0) });
    }
    return map;
  }, [spatial, offsets]);

  const bounds = useMemo(() => atlasBounds(positions), [positions]);
  const edges = useMemo(
    () => computeSpatialEdges(spatial.nodes.map((node) => node.task), positions),
    [positions, spatial],
  );

  return { spatial, positions, edges, workerById, bounds };
}
