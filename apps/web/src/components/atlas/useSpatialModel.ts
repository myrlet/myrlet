/**
 * Spatial canvas derived data: three-zone layout, positions, edges, groups.
 *
 * Memoized from the Task set, the collapsed groups, and the persisted card
 * offsets, so pan/zoom and hover never rebuild the layout.
 */

import { useLayoutEffect, useMemo, useRef } from "react";

import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { buildSpatialLayout, placementPriority } from "../spatialLayout";
import type { SpatialLayout } from "../spatialLayout";
import type { AtlasEdge, AtlasPosition } from "../workAtlasLayout";
import { computeAtlasEdges } from "../workAtlasLayout";
import { tileTasks } from "./tiledLayout";
import { projectedCardHeight, type AtlasCardMetrics } from "./atlasProjection";
import { atlasFitArea, atlasFitScale, standaloneColumnsFor } from "./atlasViewport";
import type { AtlasOffsets } from "./atlasOffsets";

export interface SpatialModel {
  readonly spatial: SpatialLayout & { metrics?: AtlasCardMetrics };
  readonly priorities: ReadonlyMap<string, number>;
  readonly positions: ReadonlyMap<string, AtlasPosition>;
  readonly edges: readonly AtlasEdge[];
  readonly workerById: ReadonlyMap<string, WorkerRecord>;
}

export function useSpatialModel(
  tasks: readonly SnapshotTaskSummary[],
  workers: readonly WorkerRecord[],
  offsets: AtlasOffsets,
  collapsedGroups: ReadonlySet<string>,
  layoutSize: { width: number; height: number } | null,
  expandedEnded: ReadonlySet<string>,
  arrangement: number,
  tiled: boolean,
): SpatialModel {
  // Remember only placement priorities, never old Task data. Telemetry can
  // replace every record while the same cards stay in their original order.
  const previous = useRef<{ arrangement: number; priorities: Map<string, number> } | null>(null);
  const priorities = useMemo(() => {
    const saved = previous.current?.arrangement === arrangement ? previous.current.priorities : null;
    return new Map(tasks.map(task => [task.id, saved?.get(task.id) ?? placementPriority(task)]));
  }, [tasks, arrangement]);
  useLayoutEffect(() => {
    if (tasks.length) previous.current = { arrangement, priorities };
  }, [arrangement, priorities, tasks.length]);
  const spatial = useMemo<SpatialModel["spatial"]>(() => {
    if (tiled && layoutSize) return tileTasks(tasks, priorities, layoutSize);
    const choices = { expandedEnded, priorities };
    if (!layoutSize) return buildSpatialLayout(tasks, collapsedGroups, 1, undefined, choices);
    const columns = standaloneColumnsFor(tasks.length, layoutSize.width);
    const area = atlasFitArea(layoutSize.width, layoutSize.height);
    return buildSpatialLayout(tasks, collapsedGroups, columns, (width, height) =>
      atlasFitScale(area, width, height), choices);
  }, [tasks, collapsedGroups, layoutSize, expandedEnded, priorities, tiled]);

  const workerById = useMemo(() => {
    const map = new Map<string, WorkerRecord>();
    for (const worker of workers) map.set(worker.workerId, worker);
    return map;
  }, [workers]);

  /* A dragged card moves its own position; a collapsed group moves only the
     summary card that stands for its root, so children stay hidden. */
  const positions = useMemo(() => {
    let moved: Map<string, AtlasPosition> | undefined;
    for (const [id, offset] of Object.entries(offsets)) {
      const base = spatial.positions.get(id);
      if (!base) continue;
      moved ??= new Map(spatial.positions);
      moved.set(id, { x: base.x + offset.x, y: base.y + offset.y });
    }
    return moved ?? spatial.positions;
  }, [spatial, offsets]);

  const edges = useMemo(() => {
    const { nodes, metrics } = spatial;
    return computeAtlasEdges(nodes.map(node => node.task), positions, metrics && {
      cardWidth: metrics.width, heightFor: state => projectedCardHeight(state, metrics),
    });
  }, [positions, spatial]);

  return { spatial, positions, edges, workerById, priorities };
}
