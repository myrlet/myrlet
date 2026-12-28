import { useCallback, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { TaskGraphViewProps } from "../TaskGraphView";
import { NODE_HEIGHT, NODE_WIDTH, type AtlasEdge, type AtlasView } from "../workAtlasLayout";
import { densityFor, visibleWorldRect, type AtlasViewportSize } from "./atlasViewport";
import { tileDensity } from "./tiledLayout";
import type { useAtlasLayout } from "./useAtlasLayout";

const COMPACT_STAGE_WIDTH = 840;
const NO_EDGES: readonly AtlasEdge[] = [];

/** The compact list and the spatial canvas use different reading orders. */
export function useAtlasWindow(
  { model: layout, dynamicFrames, filteredOutIds }: ReturnType<typeof useAtlasLayout>,
  { view, viewport, tiled, enlargedText, selectedTaskId, keyboardTask, zoomedId, nodeDragId, relationTaskIds, selectTask }: {
    view: AtlasView;
    viewport: AtlasViewportSize;
    tiled: boolean;
    enlargedText: boolean;
    selectedTaskId: string | null;
    keyboardTask: string | null;
    zoomedId: string | null;
    nodeDragId: string | null;
    relationTaskIds: ReadonlySet<string>;
    selectTask: TaskGraphViewProps["onSelectTask"];
  },
) {
  const { spatial, positions, priorities, edges, workerById } = layout;
  // A short touch screen can fit the graph only by shrinking controls to a
  // few pixels. Use the same readable rows as portrait phones in landscape.
  const [shortTouch, setShortTouch] = useState(false);
  useLayoutEffect(() => {
    const media = window.matchMedia?.("(hover: none) and (max-height: 520px)");
    if (!media) return;
    const update = () => setShortTouch(media.matches);
    update();
    media.addEventListener?.("change", update);
    return () => media.removeEventListener?.("change", update);
  }, []);
  const narrow = shortTouch || enlargedText ||
    (viewport.width > 0 && viewport.width < COMPACT_STAGE_WIDTH);
  const compactTasks = useMemo(() => narrow ? [
    ...spatial.groups.filter(group => !group.ended).flatMap(group => group.tasks),
    ...spatial.standalone,
    ...spatial.groups.filter(group => group.ended).flatMap(group => group.tasks),
  ].sort((a, b) => priorities.get(a.id)! - priorities.get(b.id)!) : [], [narrow, spatial, priorities]);
  const onSelectTask = useCallback((id: string) => {
    if (narrow) {
      selectTask(id, compactTasks.filter(t => !filteredOutIds?.has(t.id)).map(t => t.id));
      return;
    }
    const visible = spatial.nodes.filter(node => !filteredOutIds?.has(node.task.id));
    const order = visible.sort((a, b) => {
      const left = positions.get(a.task.id) ?? a;
      const right = positions.get(b.task.id) ?? b;
      return left.y - right.y || left.x - right.x;
    }).map(node => node.task.id);
    selectTask(id, order);
  }, [compactTasks, filteredOutIds, narrow, positions, selectTask, spatial.nodes]);
  const viewWorld = visibleWorldRect(view, viewport);
  // Keep the full graph for camera, navigation and map. One extra card on each
  // side covers short pans. Never unmount a selection, drag or keyboard target.
  const large = spatial.nodes.length >= 120 && !tiled && !narrow;
  const visibleNodes = !large ? spatial.nodes : spatial.nodes.filter(node => {
    const id = node.task.id;
    if (id === selectedTaskId || id === nodeDragId || id === keyboardTask || id === zoomedId) return true;
    if (!viewport.width || !viewport.height) return false;
    const { x, y } = positions.get(id) ?? node;
    return x + 2 * NODE_WIDTH >= viewWorld.x && x <= viewWorld.x + viewWorld.width + NODE_WIDTH &&
      y + 2 * NODE_HEIGHT >= viewWorld.y && y <= viewWorld.y + viewWorld.height + NODE_HEIGHT;
  });
  // Small camera moves often keep exactly the same window. Compare node
  // identities, not IDs: a new layout or corrected Task must still render.
  const lastWindow = useRef(spatial.nodes);
  const previous = lastWindow.current;
  const renderedNodes = large && previous.length === visibleNodes.length &&
    visibleNodes.every((node, i) => node === previous[i]) ? previous : visibleNodes;
  useLayoutEffect(() => { lastWindow.current = renderedNodes; }, [renderedNodes]);
  const density = spatial.metrics ? tileDensity(view.scale, spatial.metrics) : densityFor(view.scale);
  const edgesForModel = tiled ? NO_EDGES : edges;
  const model = useMemo(() => ({
    layout: { nodes: renderedNodes, width: dynamicFrames.width, height: dynamicFrames.height },
    positions,
    edges: edgesForModel,
    cardMetrics: spatial.metrics,
    workerById,
    density,
    filteredOutIds,
    relationTaskIds,
    selectedTaskId,
  }), [
    renderedNodes, dynamicFrames.width, dynamicFrames.height, positions, edgesForModel,
    spatial.metrics, workerById, density, filteredOutIds, relationTaskIds, selectedTaskId,
  ]);
  return { model, narrow, large, compactTasks, onSelectTask, viewWorld };
}
