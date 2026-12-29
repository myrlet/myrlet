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

import { useCallback, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { MutableRefObject } from "react";

import type { SnapshotTaskSummary, WorkerRecord } from "../api/types";
import { DEFAULT_ATLAS_STORAGE_KEY } from "./atlas/atlasOffsets";
import { AtlasCanvas } from "./atlas/AtlasCanvas";
import { AtlasEmptyBoard } from "./atlas/AtlasChrome";
import { AtlasGroupFrames } from "./atlas/AtlasGroupFrames";
import { switchCanvasLayout } from "./workspace/switchCanvasLayout";
import { AtlasToolbar } from "./atlas/AtlasToolbar";
import { AtlasCompactList } from "./atlas/AtlasCompactList";
import type { AtlasView } from "./workAtlasLayout";
import type { TaskRelationIndex } from "../model/taskRelations";
import { useAtlasCameraActions } from "./atlas/useAtlasCameraActions";
import { useAtlasHighlights } from "./atlas/useAtlasHighlights";
import { useAtlasLayout } from "./atlas/useAtlasLayout";
import { useAtlasWindow } from "./atlas/useAtlasWindow";
import { useAtlasFlight } from "./atlas/useAtlasFlight";
import { useAtlasOffsets } from "./atlas/useAtlasOffsets";
import { useAtlasPointer } from "./atlas/useAtlasPointer";
import { useAtlasViewport, useStageSize, type CameraBookmark } from "./atlas/useAtlasViewport";
import { useRelationFocus } from "./atlas/useRelationFocus";
import { canvasSelection, useWorkspaceStore } from "../state/useWorkspaceStore";
import type { SpatialGroup } from "./spatialLayout";
import { toggleIn } from "../shared/toggleIn";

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
    allTasks,
    filterActive,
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
  const selectedTaskId = useMemo(() => selected && allTasks.some(t => t.id === selected) ? selected : null,
    [allTasks, selected]);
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

  const [layoutSize, setLayoutSize] = useState<{ width: number; height: number } | null>(null);
  const standaloneMeasureKeyRef = useRef<string | null>(null);

  const layout = useAtlasLayout(props, {
    offsets, collapsedGroups, expandedEnded, arrangement, tiled, viewport, layoutSize,
  });
  const { layoutTasks, metrics, dynamicFrames, bounds, focusPosition, filteredOutIds } = layout;
  const { spatial, positions, edges } = layout.model;
  const {
    overlayOpen, keyboardTask, setKeyboardTask, hoveredTaskId, setHoveredTaskId,
    relatedIds, isolateSubgraph, activeSubgraph,
  } = useAtlasHighlights(props, edges, selectedTaskId, isolated);

  const camera = useAtlasViewport({
    camera: tiled ? undefined : props.camera,
    viewport,
    metrics,
    stageRef,
    bounds,
    focusPosition,
    layoutReady: layoutSize !== null,
    anchors: spatial.groups,
    positions,
    selectedTaskId,
    scopeKey,
  });
  const { view, setView, animating, fit, focusSelected, resetZoom, flyTo } = camera;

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
      setLayoutSize(null);
      return;
    }
    const element = stageRef.current;
    if (!element) return;
    const key = `${scopeKey}::${layoutTasks.length}`;
    if (standaloneMeasureKeyRef.current === key) return;
    const width = element.clientWidth;
    if (width <= 0) return;
    standaloneMeasureKeyRef.current = key;
    const height = element.clientHeight;
    setLayoutSize(last => last?.width === width && last.height === height ? last : { width, height });
  }, [layoutTasks.length, scopeKey, viewport.width]);

  const pointer = useAtlasPointer({
    stageRef,
    view,
    setView,
    basePositions: spatial.positions,
    offsetsRef,
    setOffsets,
    saveOffsets,
    onClearSelection,
  });

  const { zoomedId, zoomToCard, zoomIn, zoomOut, panToWorldPoint, onReveal } =
    useAtlasCameraActions(camera, stageRef, viewport, metrics);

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

  const { isolateSelected } = useAtlasFlight({
    controlsRef,
    viewRef,
    stageRef,
    groups: spatial.groups,
    positions,
    metrics,
    viewScale: view.scale,
    selectedTaskId,
    isolated,
    setIsolated,
    flyToTaskId,
    onFlightHandled,
    expandGroup,
    flyTo,
    fit,
    focusSelected,
    resetZoom,
    zoomIn,
    zoomOut,
    arrange,
    restore,
    focusRelations,
  });

  const toggleGroup = useCallback((group: SpatialGroup) => {
    switchCanvasLayout(stageRef.current?.parentElement ?? null, () => {
      refit.current = true;
      if (group.ended) setExpandedEnded(current => toggleIn(current, group.rootId));
      else setCollapsedGroups(current => toggleIn(current, group.rootId));
    });
  }, []);

  const { model, compact, setCompact, showListLabel, large, compactTasks, onSelectTask, viewWorld } = useAtlasWindow(layout, {
    view, viewport, tiled, enlargedText, selectedTaskId, keyboardTask, zoomedId,
    nodeDragId: pointer.nodeDragId, relationTaskIds: tiled ? relatedIds : activeSubgraph?.nodeIds ?? relatedIds, selectTask,
  });
  const empty = layoutTasks.length === 0;
  const hasManualPositions = useMemo(() => layoutTasks.some(task => !!offsets[task.id]), [layoutTasks, offsets]);
  const focus = useMemo(() => ({
    overlayOpen,
    selectedTaskId,
    hoveredTaskId: isolateSubgraph ? null : hoveredTaskId,
    subgraph: activeSubgraph,
    onHover: setHoveredTaskId,
    onKeyboardTask: setKeyboardTask,
    onReveal,
    onZoom: zoomToCard,
    zoomedId,
    onFit: fit,
    onSelectTask,
  }), [
    overlayOpen, selectedTaskId, hoveredTaskId, activeSubgraph, isolateSubgraph, setHoveredTaskId,
    onReveal, zoomToCard, zoomedId, fit, onSelectTask,
  ]);

  return (
    <div className="atlas-board" data-large={large || undefined}>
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
          compact && !empty ? (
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
      {empty ? null : (
        <AtlasToolbar
          compact={compact}
          showListLabel={showListLabel}
          onToggleList={() => {
            setHoveredTaskId(null);
            setKeyboardTask(null);
            setCompact(!compact);
          }}
          tiles={spatial.metrics}
          onToggleTiles={toggleTiles}
          nodes={spatial.nodes}
          filteredOutIds={filteredOutIds}
          positions={positions}
          bounds={bounds}
          viewWorld={viewWorld}
          onPanTo={panToWorldPoint}
          onLocate={id => {
            useWorkspaceStore.getState().locateTask(id);
            controlsRef.current?.flyToTask(id, 1);
          }}
          scale={view.scale}
          zoomIn={zoomIn}
          zoomOut={zoomOut}
          resetZoom={resetZoom}
          onFit={fit}
          isolated={isolated}
          selectedTaskId={selectedTaskId}
          onIsolateSelected={isolateSelected}
          hasManualPositions={hasManualPositions}
          onArrange={arrange}
        />
      )}
    </div>
  );
}
