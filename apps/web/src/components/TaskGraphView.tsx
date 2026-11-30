/**
 * Work Atlas — interactive spatial canvas for real Task relationships.
 *
 * Composition only: the deterministic layout lives in `workAtlasLayout`, the
 * camera in `atlas/useAtlasViewport`, persisted offsets in
 * `atlas/useAtlasOffsets`, and pointer gestures in `atlas/useAtlasPointer`.
 * Everything shown is factual — five Task states, the current Delivery, and
 * Harness-reported Progress only. Positions are presentation state: dragging a
 * card never mutates Task data.
 */

import { useCallback, useEffect, useRef } from "react";
import type { MutableRefObject } from "react";

import type { SnapshotTaskSummary, TaskRecord, WorkerRecord } from "../api/types";
import { DEFAULT_ATLAS_STORAGE_KEY } from "./atlas/atlasOffsets";
import { AtlasCanvas } from "./atlas/AtlasCanvas";
import { Crosshair, LayoutGrid, Maximize2, PanelRight, RotateCcw } from "lucide-react";

import { AtlasEmptyBoard } from "./atlas/AtlasChrome";
import { AtlasMinimap } from "./atlas/AtlasMinimap";
import {
  ZOOM_FACTOR,
  centerOnWorldPoint,
  densityFor,
  visibleWorldRect,
} from "./atlas/atlasViewport";
import { useAtlasFocus } from "./atlas/useAtlasFocus";
import { useAtlasModel } from "./atlas/useAtlasModel";
import { useAtlasOffsets } from "./atlas/useAtlasOffsets";
import { useAtlasPointer } from "./atlas/useAtlasPointer";
import { useAtlasViewport } from "./atlas/useAtlasViewport";

export interface TaskGraphControls {
  fit: () => void;
  focusSelected: () => void;
  resetZoom: () => void;
  zoomIn: () => void;
  zoomOut: () => void;
  arrange: () => void;
  restore: () => void;
}

/** Board-owned camera state only; Task counts belong to the workspace. */
export interface AtlasBoardMeta {
  zoomPercent: number;
  canRestore: boolean;
}

export interface TaskGraphViewProps {
  /** Matching Tasks: the Board draws only these in `hide` mode. */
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
  readonly onToggleInspector: () => void;
  readonly onClearFilter: () => void;
  readonly onFit: () => void;
  readonly onArrange: () => void;
  readonly onRestore: () => void;
  readonly onSelectTask: (taskId: string) => void;
  readonly onClearSelection: () => void;
  readonly onBoardMetaChange: (meta: AtlasBoardMeta) => void;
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
    onToggleInspector,
    onClearFilter,
    onFit,
    onArrange,
    onRestore,
    onSelectTask,
    onClearSelection,
    onBoardMetaChange,
    controlsRef,
  } = props;
  const storageKey = props.storageKey ?? DEFAULT_ATLAS_STORAGE_KEY;

  const stageRef = useRef<HTMLElement | null>(null);
  const { offsets, offsetsRef, setOffsets, saveOffsets, restoreSnapshot, arrange, restore } =
    useAtlasOffsets(storageKey);
  /* Dim keeps the full layout so nothing moves; Hide lays out only matches. */
  const layoutTasks = filterMode === "dim" ? allTasks : tasks;
  const { layout, positions, edges, workerById, bounds } = useAtlasModel(layoutTasks, workers, offsets);
  const matchingIds = new Set(tasks.map((task) => task.id));
  const filteredOutIds =
    filterMode === "dim" && filterActive
      ? new Set(layoutTasks.filter((task) => !matchingIds.has(task.id)).map((task) => task.id))
      : null;
  const { hoveredTaskId, setHoveredTaskId, subgraph } = useAtlasFocus(edges, selectedTaskId);
  const {
    view,
    setView,
    viewport,
    zoomPercent,
    fit,
    focusSelected,
    resetZoom,
    zoomTo,
  } = useAtlasViewport({
    stageRef,
    bounds,
    anchors: layout.anchors,
    positions,
    selectedTaskId,
    /* A scope or status-filter change reframes the visible set: no card may
       start cropped, and a filtered board must not keep the unfiltered frame. */
    scopeKey, 
  });
  const pointer = useAtlasPointer({
    stageRef,
    view,
    setView,
    basePositions: layout.positions,
    offsetsRef,
    setOffsets,
    saveOffsets,
    onClearSelection,
  });

  const zoomIn = useCallback(() => zoomTo((scale) => scale * ZOOM_FACTOR), [zoomTo]);
  const zoomOut = useCallback(() => zoomTo((scale) => scale / ZOOM_FACTOR), [zoomTo]);

  useEffect(() => {
    controlsRef.current = { fit, focusSelected, resetZoom, zoomIn, zoomOut, arrange, restore };
    return () => {
      controlsRef.current = null;
    };
  }, [arrange, controlsRef, fit, focusSelected, resetZoom, zoomIn, zoomOut, restore]);

  useEffect(() => {
    onBoardMetaChange({
      zoomPercent,
      canRestore: restoreSnapshot !== null,
    });
  }, [onBoardMetaChange, restoreSnapshot, zoomPercent]);

  const panToWorldPoint = useCallback(
    (point: { x: number; y: number }) => {
      setView((previous) =>
        centerOnWorldPoint(previous, point.x, point.y, viewport.width, viewport.height),
      );
    },
    [setView, viewport.height, viewport.width],
  );

  const viewWorld = visibleWorldRect(view, viewport);
  const density = densityFor(view.scale);

  return (
    <div className="atlas-board">
      {/* The legend explains the three real line styles and only appears when
          the board actually draws a relation; the actions are always present
          so the Inspector stays reachable on a flat board. */}
      <div className="atlas-toolbar" role="toolbar" aria-label="Board controls">
        {edges.length === 0 ? null : (
          <ul className="atlas-legend" aria-label="Relationship line styles">
            <li className="atlas-legend-item">
              <span className="atlas-legend-line" data-kind="parent" aria-hidden="true" />
              <span>Parent</span>
            </li>
            <li className="atlas-legend-item">
              <span className="atlas-legend-line" data-kind="dependency" aria-hidden="true" />
              <span>Dependency</span>
            </li>
            <li className="atlas-legend-item">
              <span className="atlas-legend-line" data-kind="source" aria-hidden="true" />
              <span>Retry</span>
            </li>
          </ul>
        )}
        <span className="atlas-dock-spacer" />
        <div className="atlas-dock-actions">
            <button type="button" className="atlas-floating-btn" title="Fit board (F)" onClick={onFit}>
              <Maximize2 size={12} aria-hidden="true" />
              <span>Fit</span>
            </button>
            {selectedTaskId === null ? null : (
              <button
                type="button"
                className="atlas-floating-btn"
                title="Center selected Task (Shift+F)"
                onClick={focusSelected}
              >
                <Crosshair size={12} aria-hidden="true" />
                <span>Focus</span>
              </button>
            )}
            {restoreSnapshot === null ? null : (
              <button type="button" className="atlas-floating-btn" title="Restore previous layout" onClick={onRestore}>
                <RotateCcw size={12} aria-hidden="true" />
                <span>Restore</span>
              </button>
            )}
            <button type="button" className="atlas-floating-btn" title="Arrange board layout" onClick={onArrange}>
              <LayoutGrid size={12} aria-hidden="true" />
              <span>Arrange</span>
            </button>
            <span className="atlas-floating-divider" aria-hidden="true" />
          <button
            type="button"
            className="atlas-floating-btn"
            data-active={inspectorOpen}
            aria-pressed={inspectorOpen}
            title="Toggle Inspector (I)"
            onClick={onToggleInspector}
          >
            <PanelRight size={12} aria-hidden="true" />
            <span>Inspector</span>
          </button>
        </div>
      </div>

      <AtlasCanvas
        stageRef={stageRef}
        frame={{ view, panning: pointer.panning }}
        model={{
          layout,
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
          subgraph,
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
          layoutTasks.length === 0 ? (
            <AtlasEmptyBoard
              activeStatusLabel={activeStatusLabel}
              filterActive={filterActive}
              onClearFilter={onClearFilter}
            />
          ) : null
        }
      >
        <AtlasMinimap
          nodes={layout.nodes}
          positions={positions}
          bounds={bounds}
          viewWorld={viewWorld}
          onPanTo={panToWorldPoint}
        />
        {layoutTasks.length === 0 ? null : (
          <>
            <div className="atlas-hint">
              Drag empty space or scroll to pan · Drag cards to move · ⌘/Ctrl +
              scroll to zoom · F fits this category
            </div>
          </>
        )}
      </AtlasCanvas>
    </div>
  );
}
