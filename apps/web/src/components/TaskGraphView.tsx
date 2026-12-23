/**
 * Work Atlas — the spatial canvas.
 *
 * The canvas places related trees and standalone tasks of every status in
 * the same world. The deterministic layout lives in
 * `spatialLayout`, the camera in `atlas/useAtlasViewport`, persisted offsets in
 * `atlas/useAtlasOffsets`, and pointer gestures in `atlas/useAtlasPointer`.
 * Everything shown is factual — the Hub's Task states and Harness-reported Round
 * Progress only. Positions are presentation state: dragging a card never mutates a Task.
 */

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { MutableRefObject } from "react";

import type { SnapshotTaskSummary, WorkerRecord } from "../api/types";
import { DEFAULT_ATLAS_STORAGE_KEY } from "./atlas/atlasOffsets";
import { AtlasCanvas } from "./atlas/AtlasCanvas";
import { AtlasEmptyBoard } from "./atlas/AtlasChrome";
import { AtlasGroupFrames } from "./atlas/AtlasGroupFrames";
import { switchCanvasLayout } from "./workspace/switchCanvasLayout";
import { AtlasToolbar } from "./atlas/AtlasToolbar";
import {
  MAX_SCALE,
  ZOOM_FACTOR,
  centerOnWorldPoint,
  densityFor,
  visibleWorldRect,
} from "./atlas/atlasViewport";
import { AtlasCompactList } from "./atlas/AtlasCompactList";
import { cardWidthFor, projectSpatialFrames } from "./atlas/atlasProjection";
import { computeConnectedSubgraph, NODE_HEIGHT, NODE_HEIGHT_COMPACT, NODE_WIDTH, type AtlasEdge, type AtlasView } from "./workAtlasLayout";
import { useAtlasFocus } from "./atlas/useAtlasFocus";
import { useAtlasOffsets } from "./atlas/useAtlasOffsets";
import { useAtlasPointer } from "./atlas/useAtlasPointer";
import { tileBounds, tileDensity } from "./atlas/tiledLayout";
import { useAtlasViewport, useStageSize, type CameraBookmark } from "./atlas/useAtlasViewport";
import { useRelationFocus } from "./atlas/useRelationFocus";
import { useSpatialModel } from "./atlas/useSpatialModel";
import { canvasSelection, useWorkspaceStore } from "../state/useWorkspaceStore";
import { placementPriority, type SpatialGroup } from "./spatialLayout";
import { toggleIn } from "../shared/toggleIn";
import { useDispatchFacts } from "../state/DispatchContext";
import { dependencyPeersOf } from "../model/taskDependencyHighlight";
import { buildTaskRelationIndex, relatedTaskIds, type TaskRelationIndex } from "../model/taskRelations";

const DEFAULT_METRICS = { width: NODE_WIDTH, compactHeight: NODE_HEIGHT_COMPACT, standardHeight: NODE_HEIGHT };
const COMPACT_STAGE_WIDTH = 1200;
const NO_EDGES: readonly AtlasEdge[] = [];
const NO_TASKS: readonly SnapshotTaskSummary[] = [];

export interface TaskGraphControls {
  getCamera: () => AtlasView;
  fit: () => void;
  focusSelected: () => void;
  resetZoom: () => void;
  zoomIn: () => void;
  zoomOut: () => void;
  arrange: () => void;
  restore: () => void;
  /** Frame one Task and its directly connected nodes in the canvas. */
  focusRelations: (taskId: string) => void;
  /** Smoothly center (and optionally zoom in on) one Task's card. */
  flyToTask: (taskId: string, minScale?: number) => void;
  /** Toggle the panned-lineage isolation for the selected Task. */
  isolateSelected: () => void;
}

export interface TaskGraphViewProps {
  /** Matching Tasks: the cards the current narrowing admits. */
  readonly tasks: readonly SnapshotTaskSummary[];
  /**
   * Every Task in scope. The layout always uses this set, so a filtered board
   * keeps every card in place and mutes the non-matches instead of moving them.
   */
  readonly allTasks: readonly SnapshotTaskSummary[];
  /** Whether a status/query narrowing is active at all. */
  readonly filterActive: boolean;
  /** Workers for claimed-Task presence; a missing record is "unknown". */
  readonly workers: readonly WorkerRecord[];
  /** Every loaded Task, so card highlighting and arrows follow global relations. */
  readonly relationIndex?: TaskRelationIndex;

  readonly camera?: MutableRefObject<CameraBookmark | null>;
  readonly previewTask?: string | null;
  readonly activeStatusLabel: string | null;
  /** Everything that should re-frame the camera: scope, mode, and narrowing. */
  readonly scopeKey: string;
  /** A Task the workspace wants the camera to fly to (slots or relations). */
  readonly flyToTaskId?: string | null;
  /** Called once the requested flight has been consumed. */
  readonly onFlightHandled?: () => void;
  readonly onClearFilter: () => void;
  /** All is the complete Task set; Active is an explicit temporary scope. */
  readonly onShowAll?: () => void;
  readonly onSelectTask: (taskId: string, order?: string[]) => void;
  readonly onClearSelection: () => void;
  readonly controlsRef: MutableRefObject<TaskGraphControls | null>;
  readonly storageKey?: string;
  /** Standalone history count tucked below the canvas (for quiet-canvas empty state). */
  readonly standaloneHistoryCount?: number;
  readonly onOpenHistory?: () => void;
}

export function TaskGraphView(props: TaskGraphViewProps) {
  const {
    tasks,
    allTasks,
    filterActive,
    workers,
    relationIndex,
    activeStatusLabel,
    scopeKey,
    flyToTaskId = null,
    onFlightHandled,
    onClearFilter,
    onShowAll,
    onSelectTask: selectTask,
    onClearSelection,
    controlsRef,
    standaloneHistoryCount = 0,
    onOpenHistory,
  } = props;
  const selection = useWorkspaceStore(canvasSelection);
  const selected = props.previewTask ?? selection;
  const selectedTaskId = selected && allTasks.some(t => t.id === selected) ? selected : null;
  const setIsolated = useWorkspaceStore(s => s.setIsolated);
  const storageKey = props.storageKey ?? DEFAULT_ATLAS_STORAGE_KEY;

  const stageRef = useRef<HTMLElement | null>(null);
  const textProbeRef = useRef<HTMLSpanElement | null>(null);
  const { viewport, enlargedText } = useStageSize(stageRef, textProbeRef);
  const [tiled, setTiled] = useState(false);
  const graphOffsets = useAtlasOffsets(storageKey);
  const tileOffsets = useAtlasOffsets(null);
  const {
    offsets,
    offsetsRef,
    setOffsets,
    saveOffsets,
    resetPositions,
  } = tiled ? tileOffsets : graphOffsets;

  const [collapsedGroups, setCollapsedGroups] = useState<ReadonlySet<string>>(
    () => new Set<string>(),
  );
  const [expandedEnded, setExpandedEnded] = useState<ReadonlySet<string>>(() => new Set());
  const [arrangement, setArrangement] = useState(0);
  const refit = useRef(false);
  const isolated = useWorkspaceStore(s => s.isolated);

  /* Measure the settled stage once for a given
     layout scope and Task count. A window resize within that scope never
     reshuffles a board the operator is reading, but a new scope or a changed
     Task set recomputes the grid it actually needs. */
  const [layoutSize, setLayoutSize] = useState<{ width: number; height: number } | null>(null);
  const standaloneMeasureKeyRef = useRef<string | null>(null);

  /* A zero-result filter must be zero everywhere. Supplemental relationship
     context is only useful once there is at least one matching Task. The full
     in-scope set is always laid out, so a filter mutes cards in place instead
     of moving them. */
  const zeroMatch = filterActive && tasks.length === 0;
  const layoutTasks = zeroMatch ? NO_TASKS : allTasks;
  const { spatial, positions, edges, workerById, priorities } = useSpatialModel(
    layoutTasks,
    workers,
    offsets,
    collapsedGroups,
    tiled && viewport.width ? viewport : layoutSize,
    expandedEnded,
    arrangement,
    tiled,
  );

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
  const overlayOpen = useWorkspaceStore(state => !!state.surface && !["chat", "documents", "inbox"].includes(state.surface.kind));
  const [keyboardTask, setKeyboardTask] = useState<string | null>(null);
  const { hoveredTaskId, setHoveredTaskId, subgraph } = useAtlasFocus(edges, selectedTaskId, keyboardTask);
  const { prs } = useDispatchFacts();
  const graph = useMemo(() => relationIndex ?? buildTaskRelationIndex(allTasks), [relationIndex, allTasks]);
  const relatedIds = useMemo(() => {
    const id = hoveredTaskId ?? keyboardTask ?? selectedTaskId;
    const ids = new Set(relatedTaskIds(graph, id));
    if (!id) return ids;
    const peers = dependencyPeersOf(id, allTasks);
    for (const peer of [...peers.upstream, ...peers.downstream]) ids.add(peer);
    const keys = prs.get(id);
    if (keys?.length) for (const [other, links] of prs) if (links.some(link => keys.includes(link))) ids.add(other);
    return ids;
  }, [graph, selectedTaskId, hoveredTaskId, keyboardTask, allTasks, prs]);
  /* Isolation is the same lineage computation as hover, held for a selection. */
  const isolateSubgraph = useMemo(
    () => isolated && selectedTaskId ? computeConnectedSubgraph(selectedTaskId, edges) : null,
    [edges, isolated, selectedTaskId],
  );
  const activeSubgraph = isolateSubgraph ?? subgraph;

  const {
    view,
    setView,
    zoomPercent,
    animating,
    fit,
    focusSelected,
    resetZoom,
    zoomTo,
    flyTo,
  } = useAtlasViewport({
    camera: tiled ? undefined : props.camera,
    viewport,
    metrics,
    stageRef,
    bounds,
    focusPosition,
    layoutReady: layoutSize !== null,
    anchors: spatial.groups.map((group) => ({ rootId: group.rootId, x: group.x, y: group.y })),
    positions,
    selectedTaskId,
    scopeKey,
  });

  /* Read by the selection effect without re-subscribing on every camera tick. */
  const viewRef = useRef(view);
  viewRef.current = view;
  /* Measure the settled stage for one (scope, Task count) key. A pure width
     change (the Workers rail or a window resize) is deliberately ignored, so a
     board the operator is reading is never reshaped; a new scope or a changed
     standalone count measures the grid it needs, including empty→non-empty. */
  useLayoutEffect(() => {
    if (layoutTasks.length === 0) {
      // Reset the key so the next non-empty layout measures instead of keeping
      // a column count that belonged to a vanished board.
      standaloneMeasureKeyRef.current = null;
      return;
    }
    const element = stageRef.current;
    if (!element) return;
    const width = element.clientWidth;
    if (width <= 0) return;
    const key = `${scopeKey}::${layoutTasks.length}`;
    if (standaloneMeasureKeyRef.current === key) return;
    standaloneMeasureKeyRef.current = key;
    setLayoutSize({ width, height: element.clientHeight });
  }, [layoutTasks.length, scopeKey, viewport.width]);

  const pointer = useAtlasPointer({
    stageRef,
    view,
    axisScales: { scaleX: view.scale, scaleY: view.scale },
    setView,
    basePositions: spatial.positions,
    offsetsRef,
    setOffsets,
    saveOffsets,
    onClearSelection,
  });

  const [cardZoom, setCardZoom] = useState<{ id: string; target: AtlasView } | null>(null);
  // Panning, wheel zoom and other camera changes leave the focused frame.
  const zoomedId = cardZoom && view.scale === cardZoom.target.scale &&
    view.panX === cardZoom.target.panX && view.panY === cardZoom.target.panY ? cardZoom.id : null;
  const zoomToCard = useCallback((id: string, x: number, y: number) => {
    const stage = stageRef.current;
    if (!stage || !stage.clientHeight) return;
    // A focused card stays fully inside short stages and clear of the Fit controls.
    const scale = Math.min(MAX_SCALE, (stage.clientHeight - 48) / metrics.standardHeight, (stage.clientWidth - 48) / cardWidthFor(metrics, id));
    if (scale <= 0) return;
    setCardZoom({ id, target: { scale, panX: stage.clientWidth / 2 - x * scale, panY: stage.clientHeight / 2 - y * scale } });
    flyTo(x, y, scale);
  }, [flyTo, metrics]);

  const zoomIn = useCallback(() => zoomTo((scale) => scale * ZOOM_FACTOR), [zoomTo]);
  const zoomOut = useCallback(() => zoomTo((scale) => scale / ZOOM_FACTOR), [zoomTo]);

  const restore = useCallback(() => {
    resetPositions(layoutTasks.map(task => task.id));
  }, [layoutTasks, resetPositions]);
  const toggleTiles = useCallback(() => switchCanvasLayout(stageRef.current?.parentElement ?? null, () => {
    refit.current = true;
    setTiled(value => !value);
  }), []);
  const arrange = useCallback(() => switchCanvasLayout(stageRef.current?.parentElement ?? null, () => {
    const stage = stageRef.current;
    if (!tiled && stage?.clientWidth && stage.clientHeight) {
      setLayoutSize({ width: stage.clientWidth, height: stage.clientHeight });
    }
    restore();
    if (!tiled) {
      setCollapsedGroups(new Set());
      setExpandedEnded(new Set());
    }
    setArrangement(value => value + 1);
    refit.current = true;
  }), [restore, tiled]);
  useLayoutEffect(() => {
    if (!refit.current) return;
    refit.current = false;
    fit(false);
  }, [fit, arrangement, expandedEnded, collapsedGroups, tiled]);

  const expandGroup = useCallback((group: SpatialGroup) => {
    if (group.ended) setExpandedEnded(current => new Set(current).add(group.rootId));
    else setCollapsedGroups(current => {
      const next = new Set(current);
      next.delete(group.rootId);
      return next;
    });
  }, []);

  const { focusRelations } = useRelationFocus({
    metrics,
    stageRef,
    groups: spatial.groups,
    edges,
    positions,
    setView,
    expandGroup,
  });

  /* A flight deferred by a collapsed group or a hidden stage, retried once the
     card exists and the canvas has geometry. */
  const pendingFlyToRef = useRef<string | null>(null);
  /** The one-shot request already consumed, so a parent that has not cleared it
      yet cannot re-fly it on an unrelated re-render. */
  const handledFlightRef = useRef<string | null>(null);

  /**
   * Reveal one Task's card. Returns whether the camera actually moved; a
   * collapsed group is expanded first, and a hidden or zero-sized stage defers
   * the flight so the one-shot request is not consumed by a no-op.
   */
  const flyToTask = useCallback(
    (taskId: string, minScale = 0.9): boolean => {
      const home = spatial.groups.find((group) =>
        group.tasks.some((task) => task.id === taskId),
      );
      if (home?.collapsed) {
        // Expanding re-renders the group; the retry effect below flies once the
        // child's real position exists.
        expandGroup(home);
        pendingFlyToRef.current = taskId;
        return false;
      }
      const position = positions.get(taskId);
      const element = stageRef.current;
      if (
        position === undefined ||
        element === null ||
        element.clientWidth <= 0 ||
        element.clientHeight <= 0
      ) {
        pendingFlyToRef.current = taskId;
        return false;
      }
      pendingFlyToRef.current = null;
      flyTo(position.x + cardWidthFor(metrics, taskId) / 2, position.y + metrics.standardHeight / 2, Math.max(view.scale, minScale));
      return true;
    },
    [expandGroup, flyTo, metrics, positions, spatial.groups, stageRef, view.scale, viewport.height, viewport.width],
  );

  const isolateSelected = useCallback(() => {
    if (selectedTaskId === null) return;
    setIsolated(!isolated);
    if (!isolated) flyToTask(selectedTaskId);
  }, [flyToTask, selectedTaskId, isolated, setIsolated]);

  /* A requested flight is one-shot, but only a flight that actually moved the
     camera consumes it: a deferred (collapsed/hidden) target stays pending and
     the retry effect below completes it. */
  useEffect(() => {
    if (flyToTaskId === null) {
      handledFlightRef.current = null;
      return;
    }
    if (handledFlightRef.current === flyToTaskId) return;
    if (flyToTask(flyToTaskId)) {
      handledFlightRef.current = flyToTaskId;
      onFlightHandled?.();
    }
  }, [flyToTask, flyToTaskId, onFlightHandled]);

  /* Complete a flight that was deferred by a collapsed group or a hidden stage
     once the layout and stage geometry catch up. */
  useEffect(() => {
    const pending = pendingFlyToRef.current;
    if (pending === null) return;
    if (!flyToTask(pending)) return;
    if (flyToTaskId === pending) {
      handledFlightRef.current = pending;
      onFlightHandled?.();
    }
  }, [flyToTask, flyToTaskId, onFlightHandled]);

  useEffect(() => {
    if (selectedTaskId === null) setIsolated(false);
  }, [selectedTaskId, setIsolated]);

  useEffect(() => {
    controlsRef.current = {
      getCamera: () => ({ ...viewRef.current }),
      fit,
      focusSelected,
      resetZoom,
      zoomIn,
      zoomOut,
      arrange,
      restore,
      focusRelations,
      flyToTask,
      isolateSelected,
    };
    return () => {
      controlsRef.current = null;
    };
  }, [
    arrange,
    controlsRef,
    fit,
    flyToTask,
    focusSelected,
    focusRelations,
    isolateSelected,
    resetZoom,
    restore,
    zoomIn,
    zoomOut,
  ]);

  const panToWorldPoint = useCallback(
    (point: { x: number; y: number }) => {
      setView((previous) =>
        centerOnWorldPoint(previous, point.x, point.y, viewport.width, viewport.height),
      );
    },
    [setView, viewport.height, viewport.width],
  );

  const toggleGroup = useCallback((group: SpatialGroup) => {
    switchCanvasLayout(stageRef.current?.parentElement ?? null, () => {
      refit.current = true;
      if (group.ended) setExpandedEnded(current => toggleIn(current, group.rootId));
      else setCollapsedGroups(current => toggleIn(current, group.rootId));
    });
  }, []);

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
  const onReveal = useCallback((dx: number, dy: number) => setView(previous => ({
    ...previous, panX: previous.panX + dx, panY: previous.panY + dy,
  })), [setView]);
  const viewWorld = visibleWorldRect(view, viewport);
  const density = spatial.metrics ? tileDensity(view.scale, spatial.metrics) : densityFor(view.scale);
  const empty = layoutTasks.length === 0;
  const edgesForModel = useMemo(() => tiled ? NO_EDGES : edges, [tiled, edges]);
  const model = useMemo(() => ({
    layout: { nodes: spatial.nodes, width: dynamicFrames.width, height: dynamicFrames.height },
    positions,
    edges: edgesForModel,
    cardMetrics: spatial.metrics,
    workerById,
    density,
    filteredOutIds,
    relationTaskIds: relatedIds,
    selectedTaskId,
  }), [
    spatial.nodes, dynamicFrames.width, dynamicFrames.height, positions, edgesForModel,
    spatial.metrics, workerById, density, filteredOutIds, relatedIds, selectedTaskId,
  ]);
  const focus = useMemo(() => ({
    overlayOpen,
    selectedTaskId,
    hoveredTaskId,
    subgraph: activeSubgraph,
    onHover: setHoveredTaskId,
    onKeyboardTask: setKeyboardTask,
    onReveal,
    onZoom: zoomToCard,
    zoomedId,
    onFit: fit,
    onSelectTask,
  }), [
    overlayOpen, selectedTaskId, hoveredTaskId, activeSubgraph, setHoveredTaskId,
    onReveal, zoomToCard, zoomedId, fit, onSelectTask,
  ]);

  return (
    <div className="atlas-board">
      <AtlasCanvas
        stageRef={stageRef}
        frame={{ view, panning: pointer.panning, animating }}
        model={model}
        focus={focus}
        interaction={{
          draggingTaskId: pointer.nodeDragId,
          onPointerDown: pointer.handlePointerDown,
          onPointerMove: pointer.handlePointerMove,
          onPointerUp: pointer.finishDrag,
        }}
        empty={
          empty ? (
            <AtlasEmptyBoard
              activeStatusLabel={activeStatusLabel}
              filterActive={filterActive}
              onClearFilter={() => {
                stageRef.current?.focus({ preventScroll: true });
                (onShowAll ?? onClearFilter)();
              }}
              showAll={!!onShowAll}
              standaloneHistoryCount={standaloneHistoryCount}
              onOpenHistory={onOpenHistory}
            />
          ) : null
        }
        overlays={
          <AtlasGroupFrames
            groups={dynamicFrames.groups}
            standaloneZone={dynamicFrames.standaloneZone}
            filteredOutIds={filteredOutIds}
            onToggleCollapse={toggleGroup}
          />
        }
        compactContent={
          narrow && !empty ? (
            <AtlasCompactList
              tasks={compactTasks}
              selectedTaskId={selectedTaskId}
              filteredOutIds={filteredOutIds}
              relationTaskIds={relatedIds}
              onSelectTask={onSelectTask}
            />
          ) : undefined
        }
      >
        <span ref={textProbeRef} className="atlas-text-probe" aria-hidden="true" />
      </AtlasCanvas>
        {empty || narrow ? null : (
          <>
            <AtlasToolbar
              tiles={spatial.metrics}
              onToggleTiles={toggleTiles}
              nodes={spatial.nodes}
              positions={positions}
              bounds={bounds}
              viewWorld={viewWorld}
              onPanTo={panToWorldPoint}
              zoomPercent={zoomPercent}
              zoomIn={zoomIn}
              zoomOut={zoomOut}
              resetZoom={resetZoom}
              onFit={fit}
              isolated={isolated}
              selectedTaskId={selectedTaskId}
              onIsolateSelected={isolateSelected}
              hasManualPositions={layoutTasks.some(task => !!offsets[task.id])}
              onArrange={arrange}
            />
          </>
        )}
    </div>
  );
}
