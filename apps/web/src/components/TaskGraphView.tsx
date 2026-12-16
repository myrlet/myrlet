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
import { AtlasToolbar } from "./atlas/AtlasToolbar";
import {
  MAX_SCALE,
  NARROW_STAGE_WIDTH,
  ZOOM_FACTOR,
  centerOnWorldPoint,
  densityFor,
  resolveAtlasLod,
  visibleWorldRect,
} from "./atlas/atlasViewport";
import type { AtlasLod } from "./atlas/atlasViewport";
import { AtlasCompactList } from "./atlas/AtlasCompactList";
import { projectSpatialFrames } from "./atlas/atlasProjection";
import { computeConnectedSubgraph, NODE_HEIGHT, NODE_HEIGHT_COMPACT, NODE_WIDTH, type AtlasView } from "./workAtlasLayout";
import { useAtlasFocus } from "./atlas/useAtlasFocus";
import { useAtlasOffsets } from "./atlas/useAtlasOffsets";
import { useAtlasPointer } from "./atlas/useAtlasPointer";
import { useAtlasViewport } from "./atlas/useAtlasViewport";
import { useRelationFocus } from "./atlas/useRelationFocus";
import { useSpatialModel } from "./atlas/useSpatialModel";
import { canvasSelection, useWorkspaceStore } from "../state/useWorkspaceStore";
import { toggleIn } from "../shared/toggleIn";
import { buildTaskRelationIndex, relatedTaskIds, type TaskRelationIndex } from "../model/taskRelations";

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
  const selected = useWorkspaceStore(canvasSelection);
  const selectedTaskId = selected && allTasks.some(t => t.id === selected) ? selected : null;
  const setIsolated = useWorkspaceStore(s => s.setIsolated);
  const storageKey = props.storageKey ?? DEFAULT_ATLAS_STORAGE_KEY;

  const stageRef = useRef<HTMLElement | null>(null);
  const {
    offsets,
    offsetsRef,
    setOffsets,
    saveOffsets,
    restoreSnapshot,
    arrange,
    restore,
  } = useAtlasOffsets(storageKey);

  const [collapsedGroups, setCollapsedGroups] = useState<ReadonlySet<string>>(
    () => new Set<string>(),
  );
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
  const layoutTasks = zeroMatch ? [] : allTasks;
  const { spatial, positions, edges, workerById } = useSpatialModel(
    layoutTasks,
    workers,
    offsets,
    collapsedGroups,
    layoutSize,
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
          compactHeight: NODE_HEIGHT_COMPACT,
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
  const overlayOpen = useWorkspaceStore(state => state.surface !== null);
  const [keyboardTask, setKeyboardTask] = useState<string | null>(null);
  const { hoveredTaskId, setHoveredTaskId, subgraph } = useAtlasFocus(edges, selectedTaskId, keyboardTask);
  /* Selection focus is the one-hop upstream/downstream relation from the whole
     loaded Snapshot, not only the laid-out edges: a sibling root or a filtered
     Task still stays related and readable. */
  const graph = useMemo(() => relationIndex ?? buildTaskRelationIndex(allTasks), [relationIndex, allTasks]);
  const relatedIds = useMemo(
    () => relatedTaskIds(graph, hoveredTaskId ?? selectedTaskId),
    [graph, selectedTaskId, hoveredTaskId],
  );
  /* Isolation is the same lineage computation as hover, held for a selection. */
  const isolateSubgraph = useMemo(
    () => isolated && selectedTaskId ? computeConnectedSubgraph(selectedTaskId, edges) : null,
    [edges, isolated, selectedTaskId],
  );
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
    flyTo,
  } = useAtlasViewport({
    stageRef,
    bounds,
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
    const scale = Math.min(MAX_SCALE, (stage.clientHeight - 48) / NODE_HEIGHT, (stage.clientWidth - 48) / NODE_WIDTH);
    if (scale <= 0) return;
    setCardZoom({ id, target: { scale, panX: stage.clientWidth / 2 - x * scale, panY: stage.clientHeight / 2 - y * scale } });
    flyTo(x, y, scale);
  }, [flyTo]);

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
    setIsolated(!isolated);
    const position = positions.get(selectedTaskId);
    if (!isolated && position) flyTo(position.x + NODE_WIDTH / 2, position.y + NODE_HEIGHT / 2, Math.max(view.scale, 0.9));
  }, [flyTo, positions, selectedTaskId, view.scale, isolated, setIsolated]);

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

  const toggleGroup = useCallback((rootId: string) => {
    setCollapsedGroups((current) => toggleIn(current, rootId));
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
  const narrow = shortTouch || (viewport.width > 0 && viewport.width < NARROW_STAGE_WIDTH);
  const onSelectTask = (id: string) => {
    if (narrow) {
      selectTask(id, layoutTasks.filter(t => !filteredOutIds?.has(t.id)).map(t => t.id));
      return;
    }
    const visible = spatial.nodes.filter(node => !filteredOutIds?.has(node.task.id));
    const order = visible.sort((a, b) => {
      const left = positions.get(a.task.id) ?? a;
      const right = positions.get(b.task.id) ?? b;
      return left.y - right.y || left.x - right.x;
    }).map(node => node.task.id);
    selectTask(id, order);
  };
  const viewWorld = visibleWorldRect(view, viewport);
  const density = densityFor(view.scale);
  const empty = layoutTasks.length === 0;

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
          overlayOpen,
          selectedTaskId,
          hoveredTaskId,
          subgraph: activeSubgraph,
          onHover: setHoveredTaskId,
          onKeyboardTask: setKeyboardTask,
          onReveal: (dx, dy) => setView(previous => ({ ...previous, panX: previous.panX + dx, panY: previous.panY + dy })),
          onZoom: zoomToCard,
          zoomedId,
          onFit: fit,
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
      />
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
              onFit={fit}
              isolated={isolated}
              selectedTaskId={selectedTaskId}
              onIsolateSelected={isolateSelected}
              restoreSnapshot={restoreSnapshot !== null}
              onArrange={arrange}
              onRestore={restore}
            />
          </>
        )}
    </div>
  );
}
