/**
 * Work Atlas — the spatial canvas.
 *
 * The canvas places related trees and standalone tasks of every status in
 * the same world. The deterministic layout lives in
 * `spatialLayout`, the camera in `atlas/useAtlasViewport`, persisted offsets in
 * `atlas/useAtlasOffsets`, and pointer gestures in `atlas/useAtlasPointer`.
 * Everything shown is factual — six Task states and Harness-reported Progress
 * only. Positions are presentation state: dragging a card never mutates a Task.
 */

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { MutableRefObject } from "react";

import type { SnapshotTaskSummary, WorkerRecord } from "../api/types";
import { DEFAULT_ATLAS_STORAGE_KEY } from "./atlas/atlasOffsets";
import { AtlasCanvas } from "./atlas/AtlasCanvas";
import { AtlasEmptyBoard } from "./atlas/AtlasChrome";
import { AtlasGroupFrames } from "./atlas/AtlasGroupFrames";
import { AtlasToolbar } from "./atlas/AtlasToolbar";
import {
  ATLAS_EDGE_CLEARANCE,
  NARROW_STAGE_WIDTH,
  ZOOM_FACTOR,
  centerOnWorldPoint,
  densityFor,
  resolveAtlasLod,
  standaloneColumnsFor,
  visibleWorldRect,
} from "./atlas/atlasViewport";
import type { AtlasLod } from "./atlas/atlasViewport";
import { AtlasCompactList } from "./atlas/AtlasCompactList";
import { projectSpatialFrames } from "./atlas/atlasProjection";
import { NODE_HEIGHT, NODE_WIDTH, nodeHeightFor, type AtlasView } from "./workAtlasLayout";
import { useAtlasFocus } from "./atlas/useAtlasFocus";
import { revealTaskInView } from "./atlas/atlasViewport";
import { useAtlasOffsets } from "./atlas/useAtlasOffsets";
import { useAtlasPointer } from "./atlas/useAtlasPointer";
import { useAtlasViewport } from "./atlas/useAtlasViewport";
import { useRelationFocus } from "./atlas/useRelationFocus";
import { useSpatialModel } from "./atlas/useSpatialModel";
import { toggleIn } from "../model/taskFilters";
import { buildTaskRelationIndex, relatedTaskIds } from "../model/taskPresentation";

export interface TaskGraphControls {
  getCamera: () => AtlasView;
  fit: () => void;
  focusSelected: () => void;
  resetZoom: () => void;
  zoomIn: () => void;
  zoomOut: () => void;
  arrange: () => void;
  restore: () => void;
  /** Frame one Task and its directly connected nodes in the Inspector-free area. */
  focusRelations: (taskId: string) => void;
  /** Smoothly center (and optionally zoom in on) one Task's card. */
  flyToTask: (taskId: string, minScale?: number) => void;
  /** Toggle the panned-lineage isolation for the selected Task. */
  isolateSelected: () => void;
}

/** Camera state plus the canvas/context split the layout actually produced. */
export interface AtlasBoardMeta {
  zoomPercent: number;
  canRestore: boolean;
  /** Cards drawn on the canvas. */
  onCanvas: number;
  /** Non-matching cards retained to explain a relationship. */
  context: number;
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
  readonly relationTasks?: readonly SnapshotTaskSummary[];
  readonly selectedTaskId: string | null;
  readonly inspectorOpen: boolean;
  readonly activeStatusLabel: string | null;
  /** Everything that should re-frame the camera: scope, mode, and narrowing. */
  readonly scopeKey: string;
  /** A Task the workspace wants the camera to fly to (slots or relations). */
  readonly returnView?: AtlasView | null;
  readonly onViewRestored?: () => void;
  readonly flyToTaskId?: string | null;
  /** Called once the requested flight has been consumed. */
  readonly onFlightHandled?: () => void;
  readonly onToggleInspector: () => void;
  readonly onClearFilter: () => void;
  /** All is the complete Task set; Active is an explicit temporary scope. */
  readonly onShowAll?: () => void;
  readonly onFit: () => void;
  readonly onArrange: () => void;
  readonly onRestore: () => void;
  readonly onSelectTask: (taskId: string) => void;
  readonly onClearSelection: () => void;
  readonly onBoardMetaChange: (meta: AtlasBoardMeta) => void;
  /** Mirrors lineage isolation so the center island can show a clear token. */
  readonly onIsolationChange?: (isolated: boolean) => void;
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
    relationTasks,
    selectedTaskId,
    inspectorOpen,
    activeStatusLabel,
    scopeKey,
    flyToTaskId = null,
    returnView,
    onViewRestored,
    onFlightHandled,
    onToggleInspector,
    onClearFilter,
    onShowAll,
    onFit,
    onArrange,
    onRestore,
    onSelectTask,
    onClearSelection,
    onBoardMetaChange,
    onIsolationChange,
    controlsRef,
    standaloneHistoryCount = 0,
    onOpenHistory,
  } = props;
  const storageKey = props.storageKey ?? DEFAULT_ATLAS_STORAGE_KEY;

  const stageRef = useRef<HTMLElement | null>(null);
  const {
    offsets,
    offsetsRef,
    setOffsets,
    saveOffsets,
    captureRestore,
    restoreSnapshot,
    arrange,
    restore,
  } = useAtlasOffsets(storageKey);

  const [collapsedGroups, setCollapsedGroups] = useState<ReadonlySet<string>>(
    () => new Set<string>(),
  );
  const [isolated, setIsolated] = useState(false);

  /* The standalone grid's columns, measured from the settled stage for one
     layout scope and Task count. A window resize within that scope never
     reshuffles a board the operator is reading, but a new scope or a changed
     Task set recomputes the grid it actually needs. */
  const [standaloneColumns, setStandaloneColumns] = useState<number | null>(null);
  const standaloneMeasureKeyRef = useRef<string | null>(null);

  /* A zero-result filter must be zero everywhere. Supplemental relationship
     context is only useful once there is at least one matching Task. The full
     in-scope set is always laid out, so a filter mutes cards in place instead
     of moving them. */
  const zeroMatch = filterActive && tasks.length === 0;
  const layoutTasks = zeroMatch ? [] : allTasks;
  const { spatial, positions, edges, workerById } = useSpatialModel(
    layoutTasks,
    workers,
    offsets,
    collapsedGroups,
    standaloneColumns ?? 1,
  );

  const dynamicFrames = useMemo(
    () =>
      projectSpatialFrames(
        spatial.groups,
        spatial.standalone,
        spatial.standaloneZone,
        positions,
        {
          width: NODE_WIDTH,
          compactHeight: nodeHeightFor("finished"),
          standardHeight: NODE_HEIGHT,
        },
      ),
    [spatial, positions],
  );

  // Frame exactly what the operator sees, including titles and edge gutters.
  const bounds = useMemo(() => {
    const frames = dynamicFrames.standaloneZone
      ? [...dynamicFrames.groups, dynamicFrames.standaloneZone] : dynamicFrames.groups;
    if (!frames.length) return null;
    const minX = Math.min(...frames.map(frame => frame.x));
    const minY = Math.min(...frames.map(frame => frame.y));
    const maxX = Math.max(...frames.map(frame => frame.x + frame.width));
    const maxY = Math.max(...frames.map(frame => frame.y + frame.height));
    return { minX, minY, width: maxX - minX, height: maxY - minY };
  }, [dynamicFrames]);

  const matchingIds = useMemo(() => new Set(tasks.map((task) => task.id)), [tasks]);
  const filteredOutIds =
    filterActive
      ? new Set(
          layoutTasks.filter((task) => !matchingIds.has(task.id)).map((task) => task.id),
        )
      : null;
  const contextCount =
    filterActive
      ? layoutTasks.filter((task) => !matchingIds.has(task.id)).length
      : 0;

  const { hoveredTaskId, setHoveredTaskId, subgraph } = useAtlasFocus(edges, selectedTaskId);
  /* Selection focus is the one-hop upstream/downstream relation from the whole
     loaded Snapshot, not only the laid-out edges: a sibling root or a filtered
     Task still stays related and readable. */
  const relatedIds = useMemo(() => {
    const graphTasks = relationTasks ?? allTasks;
    return relatedTaskIds(buildTaskRelationIndex(graphTasks), selectedTaskId);
  }, [allTasks, relationTasks, selectedTaskId]);
  /* Isolation is the same lineage computation as hover, held for a selection. */
  const isolateSubgraph = useAtlasFocus(edges, isolated ? selectedTaskId : null).subgraph;
  const activeSubgraph = isolateSubgraph ?? subgraph;

  const {
    view,
    setView,
    viewport,
    zoomPercent,
    animating,
    fit,
    focusSelected,
    resetZoom,
    zoomTo,
    flyTo, restoreCamera, revealView,
  } = useAtlasViewport({
    stageRef,
    bounds,
    inspectorOpen,
    layoutReady: standaloneColumns !== null,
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
    setStandaloneColumns(standaloneColumnsFor(layoutTasks.length, width));
  }, [layoutTasks.length, scopeKey, viewport.width]);

  const [lod, setLod] = useState<AtlasLod>(() => resolveAtlasLod(view.scale, "standard"));
  useEffect(() => {
    setLod((current) => {
      const next = resolveAtlasLod(view.scale, current);
      return next === current ? current : next;
    });
  }, [view.scale]);

  const pointer = useAtlasPointer({
    stageRef,
    view,
    axisScales: { scaleX: view.scale, scaleY: view.scale },
    setView,
    basePositions: spatial.nodes.reduce(
      (map, node) => map.set(node.task.id, { x: node.x, y: node.y }),
      new Map<string, { x: number; y: number }>(),
    ),
    offsetsRef,
    setOffsets,
    saveOffsets,
    onNodeDragStart: captureRestore,
    onClearSelection,
  });

  const zoomIn = useCallback(() => zoomTo((scale) => scale * ZOOM_FACTOR), [zoomTo]);
  const zoomOut = useCallback(() => zoomTo((scale) => scale / ZOOM_FACTOR), [zoomTo]);

  const { focusRelations } = useRelationFocus({
    stageRef,
    groups: spatial.groups,
    edges,
    positions,
    setView,
    setCollapsedGroups,
  });

  /* Selecting a Task opens the Inspector without moving the camera: the board
     stays the map it was. "Related nodes" / `Shift+F` stay the explicit focus moves.
     Reveal once per (selection, open) transition — never again just because a
     drag or a live update recomputed positions. */
  const lastRevealKeyRef = useRef<string | null>(null);
  useEffect(() => {
    if (!inspectorOpen || selectedTaskId === null) {
      lastRevealKeyRef.current = null;
      return;
    }
    const key = `${selectedTaskId}:${inspectorOpen}`;
    if (lastRevealKeyRef.current === key) return;
    // The opening fit owns this frame. A pan derived from the previous render
    // would overwrite that fit and bring back the old zoom.
    if (lastRevealKeyRef.current === null) {
      lastRevealKeyRef.current = key;
      return;
    }
    const element = stageRef.current;
    const position = positions.get(selectedTaskId);
    if (!element || position === undefined) return;
    lastRevealKeyRef.current = key;
    const viewportWidth = element.clientWidth;
    const viewportHeight = element.clientHeight;
    if (viewportWidth <= 0 || viewportHeight <= 0) return;
    /* The split Workbench is a flex sibling, so this stage is already the space
       left of it. Keep only the shared visible clearance instead of reserving
       the panel width a second time. */
    const revealed = revealTaskInView(
      { ...viewRef.current },
      position,
      { width: viewportWidth, height: viewportHeight },
      ATLAS_EDGE_CLEARANCE,
    );
    /* Only pan, and only when something actually changes. The hook reads the
       unchanged zoom and updates the pan; a card already clear of the panel
       costs nothing. */
    if (revealed.panX !== viewRef.current.panX || revealed.panY !== viewRef.current.panY) {
      revealView(revealed);
    }
  }, [inspectorOpen, selectedTaskId, positions]);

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
        setCollapsedGroups((current) => {
          const next = new Set(current);
          next.delete(home.rootId);
          return next;
        });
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
      flyTo(position.x + NODE_WIDTH / 2, position.y + NODE_HEIGHT / 2, Math.max(view.scale, minScale));
      return true;
    },
    [flyTo, positions, spatial.groups, stageRef, view.scale, viewport.height, viewport.width],
  );

  const isolateSelected = useCallback(() => {
    if (selectedTaskId === null) return;
    setIsolated((current) => {
      const next = !current;
      if (next) {
        const position = positions.get(selectedTaskId);
        if (position) {
          flyTo(position.x + NODE_WIDTH / 2, position.y + NODE_HEIGHT / 2, Math.max(view.scale, 0.9));
        }
      }
      return next;
    });
  }, [flyTo, positions, selectedTaskId, view.scale]);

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

  useLayoutEffect(() => {
    if (!returnView || !viewport.width || !viewport.height) return;
    pendingFlyToRef.current = null;
    lastRevealKeyRef.current = `${selectedTaskId}:${inspectorOpen}`;
    restoreCamera(returnView);
    onViewRestored?.();
  }, [restoreCamera, returnView, onViewRestored, selectedTaskId, inspectorOpen, viewport.width, viewport.height]);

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
  }, [selectedTaskId]);

  useEffect(() => {
    onIsolationChange?.(isolated);
  }, [isolated, onIsolationChange]);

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

  useEffect(() => {
    onBoardMetaChange({
      zoomPercent,
      canRestore: restoreSnapshot !== null,
      onCanvas: spatial.nodes.length,
      context: contextCount,
    });
  }, [
    contextCount,
    onBoardMetaChange,
    restoreSnapshot,
    spatial.nodes.length,
    zoomPercent,
  ]);

  const panToWorldPoint = useCallback(
    (point: { x: number; y: number }) => {
      setView((previous) =>
        centerOnWorldPoint(previous, point.x, point.y, viewport.width, viewport.height),
      );
    },
    [setView, viewport.height, viewport.width],
  );

  const toggleGroup = useCallback((rootId: string) => {
    setCollapsedGroups((current) => toggleIn(current, rootId));
  }, []);

  const viewWorld = visibleWorldRect(view, viewport);
  const density = densityFor(view.scale);
  const empty = layoutTasks.length === 0;
  /* A stage narrower than a readable card falls back to the compact list
     instead of shrinking the whole board into an unreadable sliver. */
  const narrow = viewport.width > 0 && viewport.width < NARROW_STAGE_WIDTH;

  return (
    <div className="atlas-board">
      <AtlasCanvas
        stageRef={stageRef}
        frame={{ view, panning: pointer.panning, animating, lod }}
        model={{
          layout: {
            nodes: spatial.nodes,
            width: dynamicFrames.width,
            height: dynamicFrames.height,
          },
          positions,
          edges,
          workerById,
          density,
          filteredOutIds,
          relationTaskIds: relatedIds,
          selectedTaskId,
        }}
        focus={{
          selectedTaskId,
          hoveredTaskId,
          subgraph: activeSubgraph,
          onHover: setHoveredTaskId,
          onSelectTask,
        }}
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
              onClearFilter={onClearFilter}
              onShowAll={onShowAll}
              standaloneHistoryCount={standaloneHistoryCount}
              onOpenHistory={onOpenHistory}
            />
          ) : null
        }
        overlays={
          <AtlasGroupFrames
            groups={dynamicFrames.groups}
            standaloneZone={dynamicFrames.standaloneZone}
            onToggleCollapse={toggleGroup}
          />
        }
        compactContent={
          narrow && !empty ? (
            <AtlasCompactList
              tasks={layoutTasks}
              selectedTaskId={selectedTaskId}
              filteredOutIds={filteredOutIds}
              relationTaskIds={relatedIds}
              onSelectTask={onSelectTask}
            />
          ) : undefined
        }
      >
        {empty || narrow ? null : (
          <>
            <AtlasToolbar
              nodes={spatial.nodes}
              positions={positions}
              bounds={bounds}
              viewWorld={viewWorld}
              onPanTo={panToWorldPoint}
              zoomPercent={zoomPercent}
              zoomIn={zoomIn}
              zoomOut={zoomOut}
              resetZoom={resetZoom}
              onFit={onFit}
              isolated={isolated}
              selectedTaskId={selectedTaskId}
              onIsolateSelected={isolateSelected}
              inspectorOpen={inspectorOpen}
              onToggleInspector={onToggleInspector}
              restoreSnapshot={restoreSnapshot !== null}
              onArrange={onArrange}
              onRestore={onRestore}
            />
          </>
        )}
      </AtlasCanvas>
    </div>
  );
}
