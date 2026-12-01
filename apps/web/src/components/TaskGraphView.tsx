/**
 * Work Atlas — the spatial canvas.
 *
 * The canvas is organised into three semantic zones (tree groups, standalone
 * active Tasks, and a Completed Dock for terminal history) instead of one grid
 * of every Task. Composition only: the deterministic layout lives in
 * `spatialLayout`, the camera in `atlas/useAtlasViewport`, persisted offsets in
 * `atlas/useAtlasOffsets`, and pointer gestures in `atlas/useAtlasPointer`.
 * Everything shown is factual — five Task states and Harness-reported Progress
 * only. Positions are presentation state: dragging a card never mutates a Task.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { MutableRefObject } from "react";

import type { SnapshotTaskSummary, TaskRecord, WorkerRecord } from "../api/types";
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
  visibleWorldRect,
} from "./atlas/atlasViewport";
import { useAtlasFocus } from "./atlas/useAtlasFocus";
import { useAtlasOffsets } from "./atlas/useAtlasOffsets";
import { useAtlasPointer } from "./atlas/useAtlasPointer";
import { useAtlasViewport } from "./atlas/useAtlasViewport";
import { useSpatialModel } from "./atlas/useSpatialModel";
import { NODE_HEIGHT, NODE_WIDTH } from "./workAtlasLayout";

export interface TaskGraphControls {
  fit: () => void;
  focusSelected: () => void;
  resetZoom: () => void;
  zoomIn: () => void;
  zoomOut: () => void;
  arrange: () => void;
  restore: () => void;
  /** Smoothly center one Task's card (used by ⌘K, slots, and relations). */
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
  readonly selectedDetail?: TaskRecord | null;
  readonly inspectorOpen: boolean;
  readonly activeStatusLabel: string | null;
  /** Everything that should re-frame the camera: scope, mode, and narrowing. */
  readonly scopeKey: string;
  /** A Task the workspace wants the camera to fly to (⌘K, slots, relations). */
  readonly flyToTaskId?: string | null;
  /** Called once the requested flight has been consumed. */
  readonly onFlightHandled?: () => void;
  readonly onToggleInspector: () => void;
  readonly onClearFilter: () => void;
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
}

export function TaskGraphView(props: TaskGraphViewProps) {
  const {
    tasks,
    allTasks,
    filterMode,
    filterActive,
    workers,
    selectedTaskId,
    selectedDetail = null,
    inspectorOpen,
    activeStatusLabel,
    scopeKey,
    flyToTaskId = null,
    onFlightHandled,
    onToggleInspector,
    onClearFilter,
    onFit,
    onArrange,
    onRestore,
    onSelectTask,
    onClearSelection,
    onBoardMetaChange,
    onIsolationChange,
    controlsRef,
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

  /* Dim keeps the full layout so nothing moves; Hide lays out only matches. */
  const layoutTasks = filterMode === "dim" ? allTasks : tasks;
  const { spatial, positions, edges, workerById, bounds } = useSpatialModel(
    layoutTasks,
    workers,
    offsets,
    collapsedGroups,
  );

  const matchingIds = useMemo(() => new Set(tasks.map((task) => task.id)), [tasks]);
  const filteredOutIds =
    filterMode === "dim" && filterActive
      ? new Set(
          layoutTasks.filter((task) => !matchingIds.has(task.id)).map((task) => task.id),
        )
      : null;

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
      archived: spatial.archived.length,
    });
  }, [onBoardMetaChange, restoreSnapshot, spatial.archived.length, spatial.nodes.length, zoomPercent]);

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
          density,
          filteredOutIds,
        }}
        focus={{
          selectedTaskId,
          selectedDetail,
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
                  title="Isolate the selected Task's lineage (F with a selection)"
                  onClick={isolateSelected}
                >
                  Isolate
                </button>
                {restoreSnapshot === null ? null : (
                  <button type="button" className="atlas-floating-btn" onClick={onRestore}>
                    Restore
                  </button>
                )}
                <button type="button" className="atlas-floating-btn" title="Arrange layout" onClick={onArrange}>
                  Arrange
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
              </div>
              {edges.length === 0 ? null : (
                <ul className="atlas-legend atlas-legend-floating" aria-label="Relationship line styles">
                  <li className="atlas-legend-item">
                    <span className="atlas-legend-line" data-kind="parent" aria-hidden="true" />
                    <span>Parent</span>
                  </li>
                  <li className="atlas-legend-item">
                    <span className="atlas-legend-line" data-kind="dependency" aria-hidden="true" />
                    <span>Dep</span>
                  </li>
                </ul>
              )}
            </div>

            <CompletedDock
              archived={spatial.archived}
              selectedTaskId={selectedTaskId}
              onSelectTask={onSelectTask}
            />
          </>
        )}
      </AtlasCanvas>
    </div>
  );
}
