/**
 * Work Atlas — the spatial canvas.
 *
 * The canvas places related trees and standalone tasks of every status in
 * the same world. The deterministic layout lives in
 * `spatialLayout`, the camera in `atlas/useAtlasViewport`, persisted offsets in
 * `atlas/useAtlasOffsets`, and pointer gestures in `atlas/useAtlasPointer`.
 * Everything shown is factual — five Task states and Harness-reported Progress
 * only. Positions are presentation state: dragging a card never mutates a Task.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { MutableRefObject } from "react";

import type { SnapshotTaskSummary, WorkerRecord } from "../api/types";
import { DEFAULT_ATLAS_STORAGE_KEY } from "./atlas/atlasOffsets";
import { AtlasCanvas } from "./atlas/AtlasCanvas";
import { AtlasEmptyBoard } from "./atlas/AtlasChrome";
import { AtlasGroupFrames } from "./atlas/AtlasGroupFrames";
import { AtlasMinimap } from "./atlas/AtlasMinimap";
import { CompletedDock } from "./atlas/CompletedDock";
import {
  ZOOM_FACTOR,
  centerOnWorldPoint,
  densityFor,
  standaloneColumnsFor,
  visibleWorldRect,
} from "./atlas/atlasViewport";
import { useAtlasFocus } from "./atlas/useAtlasFocus";
import { revealTaskInView } from "./atlas/atlasViewport";
import { useAtlasOffsets } from "./atlas/useAtlasOffsets";
import { useAtlasPointer } from "./atlas/useAtlasPointer";
import { useAtlasViewport } from "./atlas/useAtlasViewport";
import { useSpatialModel } from "./atlas/useSpatialModel";
import { NODE_HEIGHT, NODE_WIDTH } from "./workAtlasLayout";
import { computeConnectedSubgraph } from "./workAtlasLayout";
import type { TaskWorkContext } from "../model/taskContext";

export interface TaskGraphControls {
  fit: () => void;
  focusSelected: () => void;
  resetZoom: () => void;
  zoomIn: () => void;
  zoomOut: () => void;
  arrange: () => void;
  restore: () => void;
  /** Frame one Task and its directly connected nodes in the Inspector-free area. */
  focusRelations: (taskId: string) => void;
  /** Smoothly center one Task's card (used by slots and relations). */
  flyToTask: (taskId: string) => void;
  /** Toggle the panned-lineage isolation for the selected Task. */
  isolateSelected: () => void;
}

/** Camera state plus the canvas/archive split the layout actually produced. */
export interface AtlasBoardMeta {
  zoomPercent: number;
  canRestore: boolean;
  /** Cards drawn on the canvas. */
  onCanvas: number;
  /** Non-matching cards retained to explain a relationship. */
  context: number;
  /** Terminal Tasks the Completed Dock holds instead of a card. */
  archived: number;
}

export interface TaskGraphViewProps {
  /** Matching Tasks: the canvas draws only these in `hide` mode. */
  readonly tasks: readonly SnapshotTaskSummary[];
  /**
   * Every Task in scope. In `dim` mode the layout still uses this set, so a
   * filtered board keeps every card in place and mutes the non-matches.
   */
  readonly allTasks: readonly SnapshotTaskSummary[];
  readonly filterMode: "dim" | "hide";
  /** Whether a status/query narrowing is active at all. */
  readonly filterActive: boolean;
  readonly workers: readonly WorkerRecord[];
  readonly selectedTaskId: string | null;
  readonly inspectorOpen: boolean;
  readonly activeStatusLabel: string | null;
  /** Everything that should re-frame the camera: scope, mode, and narrowing. */
  readonly scopeKey: string;
  /** A Task the workspace wants the camera to fly to (slots or relations). */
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
  readonly taskContextById?: ReadonlyMap<string, TaskWorkContext>;
}

export function TaskGraphView(props: TaskGraphViewProps) {
  const {
    tasks,
    allTasks,
    filterMode,
    filterActive,
    workers,
    selectedTaskId,
    inspectorOpen,
    activeStatusLabel,
    scopeKey,
    flyToTaskId = null,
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
    taskContextById = new Map(),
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

  /* The standalone grid's columns, measured once from the settled stage.
     `null` until measured, so the first render uses the single-column default
     and the measurement only ever widens it. It is frozen after that: a window
     resize must not reshuffle a board the operator is already reading. */
  const [standaloneColumns, setStandaloneColumns] = useState<number | null>(null);

  /* A zero-result filter must be zero everywhere. Supplemental relationship
     context is only useful once there is at least one matching Task. */
  const zeroMatch = filterActive && tasks.length === 0;
  /* Dim keeps the full layout so nothing moves; Hide lays out only matches. */
  const layoutTasks = zeroMatch ? [] : filterMode === "dim" ? allTasks : tasks;
  const { spatial, positions, edges, workerById, bounds } = useSpatialModel(
    layoutTasks,
    workers,
    offsets,
    collapsedGroups,
    standaloneColumns ?? 1,
  );

  const matchingIds = useMemo(() => new Set(tasks.map((task) => task.id)), [tasks]);
  const filteredOutIds =
    filterMode === "dim" && filterActive
      ? new Set(
          layoutTasks.filter((task) => !matchingIds.has(task.id)).map((task) => task.id),
        )
      : null;
  const contextCount =
    filterActive && filterMode === "dim"
      ? layoutTasks.filter((task) => !matchingIds.has(task.id)).length
      : 0;

  const { hoveredTaskId, setHoveredTaskId, subgraph } = useAtlasFocus(edges, selectedTaskId);
  /* Isolation is the same lineage computation as hover, held for a selection. */
  const isolateSubgraph = useAtlasFocus(edges, isolated ? selectedTaskId : null).subgraph;
  const activeSubgraph = isolateSubgraph ?? subgraph;

  const {
    view,
    setView,
    viewport,
    zoomPercent,
    fit,
    focusSelected,
    resetZoom,
    zoomTo,
    flyTo,
  } = useAtlasViewport({
    stageRef,
    bounds,
    anchors: spatial.groups.map((group) => ({ rootId: group.rootId, x: group.x, y: group.y })),
    positions,
    selectedTaskId,
    scopeKey,
  });

  /* Read by the selection effect without re-subscribing on every camera tick. */
  const viewRef = useRef(view);
  viewRef.current = view;
  const panToView = useCallback(
    (next: typeof view) => setView(() => next),
    [setView],
  );

  /* Measure the settled stage once and freeze the standalone column count. The
     measurement lands after the stage gets its content height, so the displayed
     first frame and this recomputed layout are framed by the same camera code.
     A board the operator is reading is never reshaped by a later resize. */
  useEffect(() => {
    if (standaloneColumns !== null) return;
    if (layoutTasks.length === 0) return;
    const element = stageRef.current;
    if (!element) return;
    const width = element.clientWidth;
    if (width <= 0) return;
    setStandaloneColumns(standaloneColumnsFor(layoutTasks.length, width));
  }, [layoutTasks.length, standaloneColumns]);

  const pointer = useAtlasPointer({
    stageRef,
    view,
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

  /* A grouped Task is undiscoverable while its frame is collapsed, so graph
     focus expands the group first and then frames on the next layout pass. */
  const [pendingRelationFocus, setPendingRelationFocus] = useState<string | null>(null);

  const focusRelations = useCallback(
    (taskId: string) => {
      const home = spatial.groups.find((group) =>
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
      const reservedInspector = inspectorOpen && stageWidth >= 1100 ? 482 : 0;
      const availableWidth = Math.max(340, stageWidth - reservedInspector);
      const availableHeight = Math.max(220, stageHeight - 156);
      const scale = Math.max(
        0.62,
        Math.min(1.35, (availableWidth - 96) / width, availableHeight / height),
      );
      setView({
        scale,
        panX: (availableWidth - width * scale) / 2 - minX * scale,
        panY: 40 + (availableHeight - height * scale) / 2 - minY * scale,
      });
    },
    [edges, inspectorOpen, positions, setView, spatial.groups, stageRef],
  );

  /* Expand first, frame once the collapsed group's cards exist again. */
  useEffect(() => {
    if (pendingRelationFocus === null) return;
    const home = spatial.groups.find((group) => group.collapsed === false &&
      group.tasks.some((task) => task.id === pendingRelationFocus));
    if (home === undefined) return;
    setPendingRelationFocus(null);
    const frame = window.requestAnimationFrame(() => focusRelations(pendingRelationFocus));
    return () => window.cancelAnimationFrame(frame);
  }, [focusRelations, pendingRelationFocus, spatial.groups]);

  /* Selecting a Task opens the Inspector without moving the camera: the board
     stays the map it was. "关联节点" / `Shift+F` stay the explicit focus moves.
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
    const element = stageRef.current;
    const position = positions.get(selectedTaskId);
    if (!element || position === undefined) return;
    lastRevealKeyRef.current = key;
    const viewportWidth = element.clientWidth;
    const viewportHeight = element.clientHeight;
    if (viewportWidth <= 0 || viewportHeight <= 0) return;
    const reserved = viewportWidth >= 1100 ? 482 : 0;
    const revealed = revealTaskInView(
      { ...viewRef.current },
      position,
      { width: viewportWidth, height: viewportHeight },
      reserved,
    );
    /* Only pan, and only when something actually changes. The hook reads the
       unchanged zoom and updates the pan; a card already clear of the panel
       costs nothing. */
    if (revealed.panX !== viewRef.current.panX) {
      panToView(revealed);
    }
  }, [inspectorOpen, selectedTaskId, positions]);

  const flyToTask = useCallback(
    (taskId: string) => {
      const position = positions.get(taskId);
      if (!position) return;
      // Expand a collapsed group so the card is actually on screen.
      const home = spatial.groups.find((group) =>
        group.tasks.some((task) => task.id === taskId),
      );
      if (home?.collapsed) {
        setCollapsedGroups((current) => {
          const next = new Set(current);
          next.delete(home.rootId);
          return next;
        });
      }
      flyTo(position.x + NODE_WIDTH / 2, position.y + NODE_HEIGHT / 2, Math.max(view.scale, 0.9));
    },
    [flyTo, positions, spatial.groups, view.scale],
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

  /* A requested flight is one-shot: consume it so a re-render cannot re-fly. */
  useEffect(() => {
    if (flyToTaskId === null) return;
    flyToTask(flyToTaskId);
    onFlightHandled?.();
  }, [flyToTask, flyToTaskId, onFlightHandled]);

  useEffect(() => {
    if (selectedTaskId === null) setIsolated(false);
  }, [selectedTaskId]);

  useEffect(() => {
    onIsolationChange?.(isolated);
  }, [isolated, onIsolationChange]);

  useEffect(() => {
    controlsRef.current = {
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
      archived: spatial.archived.length,
    });
  }, [
    contextCount,
    onBoardMetaChange,
    restoreSnapshot,
    spatial.archived.length,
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
    setCollapsedGroups((current) => {
      const next = new Set(current);
      if (next.has(rootId)) next.delete(rootId);
      else next.add(rootId);
      return next;
    });
  }, []);

  const viewWorld = visibleWorldRect(view, viewport);
  const density = densityFor(view.scale);
  const empty = layoutTasks.length === 0;

  return (
    <div className="atlas-board">
      <AtlasCanvas
        stageRef={stageRef}
        frame={{ view, panning: pointer.panning }}
        model={{
          layout: {
            nodes: spatial.nodes,
            anchors: [],
            positions: new Map(),
            width: spatial.width,
            height: spatial.height,
          },
          positions,
          edges,
          workerById,
          taskContextById,
          density,
          filteredOutIds,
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
            />
          ) : null
        }
        overlays={<AtlasGroupFrames groups={spatial.groups} onToggleCollapse={toggleGroup} />}
      >
        {empty ? null : (
          <>
            <div className="atlas-cluster atlas-cluster-left" role="toolbar" aria-label="Canvas controls">
              <AtlasMinimap
                nodes={spatial.nodes}
                positions={positions}
                bounds={bounds}
                nodeCount={spatial.nodes.length}
                viewWorld={viewWorld}
                onPanTo={panToWorldPoint}
              />
              <div className="atlas-cluster-row">
                <div className="atlas-zoom" aria-label="Zoom">
                  <button
                    type="button"
                    className="atlas-zoom-btn"
                    aria-label="Zoom out"
                    onClick={zoomOut}
                  >
                    −
                  </button>
                  <button
                    type="button"
                    className="atlas-zoom-value tabular"
                    aria-label="Reset zoom to 100%"
                    onClick={resetZoom}
                  >
                    {zoomPercent}%
                  </button>
                  <button
                    type="button"
                    className="atlas-zoom-btn"
                    aria-label="Zoom in"
                    onClick={zoomIn}
                  >
                    +
                  </button>
                </div>
                <button type="button" className="atlas-floating-btn" title="Fit canvas (F)" onClick={onFit}>
                  Fit
                </button>
                <button
                  type="button"
                  className="atlas-floating-btn"
                  data-active={isolated}
                  aria-pressed={isolated}
                  disabled={selectedTaskId === null}
                  title="仅显示当前任务及其直接关联节点"
                  onClick={isolateSelected}
                >
                  关联节点
                </button>
                <button
                  type="button"
                  className="atlas-floating-btn"
                  data-active={inspectorOpen}
                  aria-pressed={inspectorOpen}
                  title="Toggle Inspector (I)"
                  onClick={onToggleInspector}
                >
                  Inspector
                </button>
                <details className="atlas-more-tools">
                  <summary className="atlas-floating-btn atlas-more-trigger">更多</summary>
                  <div className="atlas-more-menu">
                    <button type="button" className="atlas-more-item" onClick={onArrange}>
                      重新排列
                    </button>
                    {restoreSnapshot === null ? null : (
                      <button type="button" className="atlas-more-item" onClick={onRestore}>
                        恢复自动布局
                      </button>
                    )}
                  </div>
                </details>
                {edges.length === 0 ? null : (
                  <ul
                    className="atlas-legend atlas-legend-floating"
                    aria-label="Relationship line styles"
                  >
                    <li className="atlas-legend-item">
                      <span className="atlas-legend-line" data-kind="parent" aria-hidden="true" />
                      <span>Parent</span>
                    </li>
                    <li className="atlas-legend-item">
                      <span
                        className="atlas-legend-line"
                        data-kind="dependency"
                        aria-hidden="true"
                      />
                      <span>Dep</span>
                    </li>
                  </ul>
                )}
              </div>
            </div>

            <CompletedDock
              archived={
                zeroMatch
                  ? []
                  : spatial.archived.filter(
                      (task) => !filterActive || matchingIds.has(task.id),
                    )
              }
              selectedTaskId={selectedTaskId}
              onSelectTask={onSelectTask}
            />
          </>
        )}
      </AtlasCanvas>
    </div>
  );
}
