import { useCallback, useEffect, useLayoutEffect, useRef, type MutableRefObject, type RefObject } from "react";
import type { TaskGraphControls } from "../TaskGraphView";
import type { AtlasView } from "../workAtlasLayout";
import { cardWidthFor } from "./atlasProjection";
import type { SpatialGroup } from "../spatialLayout";

type CardMetricsArg = Parameters<typeof cardWidthFor>[0];

interface UseAtlasFlightOptions {
  readonly controlsRef: MutableRefObject<TaskGraphControls | null>;
  readonly viewRef: RefObject<AtlasView>;
  readonly stageRef: RefObject<HTMLElement | null>;
  readonly groups: readonly SpatialGroup[];
  readonly positions: ReadonlyMap<string, { readonly x: number; readonly y: number }>;
  readonly metrics: CardMetricsArg;
  readonly viewScale: number;
  readonly selectedTaskId: string | null;
  readonly isolated: boolean;
  readonly setIsolated: (isolated: boolean) => void;
  readonly flyToTaskId: string | null;
  readonly onFlightHandled?: () => void;
  readonly expandGroup: (group: SpatialGroup) => void;
  readonly flyTo: (worldX: number, worldY: number, scale: number) => void;
  readonly fit: () => void;
  readonly focusSelected: () => void;
  readonly resetZoom: () => void;
  readonly zoomIn: () => void;
  readonly zoomOut: () => void;
  readonly arrange: () => void;
  readonly restore: () => void;
  readonly focusRelations: (taskId: string) => void;
}

/**
 * Owns camera flight requests (including retries deferred by collapsed groups
 * or zero-sized stages), lineage isolation, and the imperative `controlsRef`.
 */
export function useAtlasFlight({
  controlsRef,
  viewRef,
  stageRef,
  groups,
  positions,
  metrics,
  viewScale,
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
}: UseAtlasFlightOptions) {
  const pendingFlyToRef = useRef<string | null>(null);
  const handledFlightRef = useRef<string | null>(null);

  const flyToTask = useCallback(
    (taskId: string, minScale = 0.9): boolean => {
      const home = groups.find((group) => group.tasks.some((task) => task.id === taskId));
      if (home?.collapsed) {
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
      flyTo(
        position.x + cardWidthFor(metrics, taskId) / 2,
        position.y + metrics.standardHeight / 2,
        Math.max(viewScale, minScale),
      );
      return true;
    },
    [expandGroup, flyTo, groups, metrics, positions, stageRef, viewScale],
  );

  const isolateSelected = useCallback(() => {
    if (selectedTaskId === null) return;
    setIsolated(!isolated);
    if (!isolated) flyToTask(selectedTaskId);
  }, [flyToTask, selectedTaskId, isolated, setIsolated]);

  // Commit the camera before the next frame focuses the card and measures its bounds.
  useLayoutEffect(() => {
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
    viewRef,
    zoomIn,
    zoomOut,
  ]);

  return { isolateSelected };
}
