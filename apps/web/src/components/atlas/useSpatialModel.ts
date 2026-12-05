/**
 * Spatial canvas derived data: three-zone layout, positions, edges, groups.
 *
 * Memoized from the Task set, the collapsed groups, and the persisted card
 * offsets, so pan/zoom and hover never rebuild the layout.
 */

import { useMemo } from "react";

import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import {
  GROUP_HEADER_HEIGHT,
  GROUP_PADDING,
  STANDALONE_HEADER_HEIGHT,
  buildSpatialLayout,
  computeSpatialEdges,
} from "../spatialLayout";
import type { SpatialLayout } from "../spatialLayout";
import type { AtlasEdge, AtlasPosition } from "../workAtlasLayout";
import { NODE_WIDTH, nodeHeightFor } from "../workAtlasLayout";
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
  standaloneColumns: number = 1,
): SpatialModel {
  const spatial = useMemo(
    () => buildSpatialLayout(tasks, collapsedGroups, standaloneColumns),
    [tasks, collapsedGroups, standaloneColumns],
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

  const spatialWithMovedGroups = useMemo(() => {
    const groups = spatial.groups.map((group) => {
      const placed = group.tasks
        .map((task) => {
          const pos = positions.get(task.id);
          return pos ? { pos, height: nodeHeightFor(task.status) } : null;
        })
        .filter((entry): entry is { pos: AtlasPosition; height: number } => entry !== null);
      if (placed.length === 0) return group;
      const minX = Math.min(...placed.map((entry) => entry.pos.x));
      const minY = Math.min(...placed.map((entry) => entry.pos.y));
      const maxX = Math.max(...placed.map((entry) => entry.pos.x + NODE_WIDTH));
      const maxY = Math.max(...placed.map((entry) => entry.pos.y + entry.height));
      return {
        ...group,
        x: minX - GROUP_PADDING,
        y: minY - GROUP_HEADER_HEIGHT - GROUP_PADDING / 2,
        width: maxX - minX + GROUP_PADDING * 2,
        height: maxY - minY + GROUP_HEADER_HEIGHT + GROUP_PADDING * 1.5,
      };
    });

    let standaloneZone = spatial.standaloneZone;
    if (standaloneZone !== null && spatial.standalone.length > 0) {
      const placed = spatial.standalone
        .map((task) => {
          const pos = positions.get(task.id);
          return pos ? { pos, height: nodeHeightFor(task.status) } : null;
        })
        .filter((entry): entry is { pos: AtlasPosition; height: number } => entry !== null);
      if (placed.length > 0) {
        const minX = Math.min(...placed.map((entry) => entry.pos.x));
        const minY = Math.min(...placed.map((entry) => entry.pos.y));
        const maxX = Math.max(...placed.map((entry) => entry.pos.x + NODE_WIDTH));
        const maxY = Math.max(...placed.map((entry) => entry.pos.y + entry.height));
        standaloneZone = {
          ...standaloneZone,
          x: Math.min(standaloneZone.x, minX - GROUP_PADDING),
          y: minY - STANDALONE_HEADER_HEIGHT - GROUP_PADDING / 2,
          width: Math.max(standaloneZone.width, maxX - minX + GROUP_PADDING * 2),
          height: maxY - minY + STANDALONE_HEADER_HEIGHT + GROUP_PADDING * 1.5,
        };
      }
    }

    return { ...spatial, groups, standaloneZone };
  }, [positions, spatial]);

  const bounds = useMemo(() => atlasBounds(positions), [positions]);
  const edges = useMemo(
    () => computeSpatialEdges(spatial.nodes.map((node) => node.task), positions),
    [positions, spatial],
  );

  return { spatial: spatialWithMovedGroups, positions, edges, workerById, bounds };
}
