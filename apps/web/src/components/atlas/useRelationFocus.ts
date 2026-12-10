/**
 * Frame one Task and its directly connected nodes, expanding a collapsed tree
 * group first so the target card exists before the camera moves.
 */

import { useCallback, useEffect, useState } from "react";
import type { Dispatch, MutableRefObject, SetStateAction } from "react";

import type { SpatialGroup } from "../spatialLayout";
import { NODE_HEIGHT, NODE_WIDTH } from "../workAtlasLayout";
import { computeConnectedSubgraph } from "../workAtlasLayout";
import type { AtlasEdge, AtlasPosition, AtlasView } from "../workAtlasLayout";
import { ATLAS_EDGE_CLEARANCE } from "./atlasViewport";

export function useRelationFocus({
  stageRef,
  groups,
  edges,
  positions,
  setView,
  setCollapsedGroups,
}: {
  readonly stageRef: MutableRefObject<HTMLElement | null>;
  readonly groups: readonly SpatialGroup[];
  readonly edges: readonly AtlasEdge[];
  readonly positions: ReadonlyMap<string, AtlasPosition>;
  readonly setView: Dispatch<SetStateAction<AtlasView>>;
  readonly setCollapsedGroups: Dispatch<SetStateAction<ReadonlySet<string>>>;
}): { focusRelations: (taskId: string) => void } {
  const [pendingRelationFocus, setPendingRelationFocus] = useState<string | null>(null);

  const focusRelations = useCallback(
    (taskId: string) => {
      const home = groups.find((group) =>
        group.tasks.some((task) => task.id === taskId),
      );
      if (home?.collapsed) {
        setCollapsedGroups((current) => {
          const next = new Set(current);
          next.delete(home.rootId);
          return next;
        });
        setPendingRelationFocus(taskId);
        return;
      }
      const element = stageRef.current;
      if (!element) return;
      const stageWidth = element.clientWidth;
      const stageHeight = element.clientHeight;
      if (stageWidth <= 0 || stageHeight <= 0) return;
      const subgraph = computeConnectedSubgraph(taskId, edges);
      const points = [...subgraph.nodeIds]
        .map((id) => positions.get(id))
        .filter((position): position is { x: number; y: number } => position !== undefined);
      if (points.length === 0) return;
      let minX = Infinity;
      let minY = Infinity;
      let maxX = -Infinity;
      let maxY = -Infinity;
      for (const point of points) {
        minX = Math.min(minX, point.x);
        minY = Math.min(minY, point.y);
        maxX = Math.max(maxX, point.x + NODE_WIDTH);
        maxY = Math.max(maxY, point.y + NODE_HEIGHT);
      }
      const width = Math.max(1, maxX - minX);
      const height = Math.max(1, maxY - minY);
      /* The split Workbench is a flex sibling: the stage width already excludes
         it. Reserve only the shared visible clearance, never the panel again. */
      const clearance = ATLAS_EDGE_CLEARANCE;
      const availableWidth = Math.max(340, stageWidth);
      const availableHeight = Math.max(220, stageHeight - 40 - clearance);
      const scale = Math.max(
        0.62,
        Math.min(
          1.35,
          (availableWidth - clearance * 2) / width,
          (availableHeight - clearance) / height,
        ),
      );
      setView({
        scale,
        panX: clearance + (availableWidth - clearance * 2 - width * scale) / 2 - minX * scale,
        panY: 40 + (availableHeight - clearance - height * scale) / 2 - minY * scale,
      });
    },
    [edges, groups, positions, setCollapsedGroups, setView, stageRef],
  );

  /* Expand first, frame once the collapsed group's cards exist again. */
  useEffect(() => {
    if (pendingRelationFocus === null) return;
    const home = groups.find((group) => group.collapsed === false &&
      group.tasks.some((task) => task.id === pendingRelationFocus));
    if (home === undefined) return;
    setPendingRelationFocus(null);
    const frame = window.requestAnimationFrame(() => focusRelations(pendingRelationFocus));
    return () => window.cancelAnimationFrame(frame);
  }, [focusRelations, groups, pendingRelationFocus]);

  return { focusRelations };
}
