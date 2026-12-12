/**
 * Board viewport state: pan, zoom, fit, focus, and the first frame.
 *
 * Owns the canvas transform and the stage's measured size. Persisted card
 * offsets and pointer gestures live in their own hooks; this one only answers
 * "where is the camera".
 */

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { Dispatch, RefObject, SetStateAction } from "react";

import { NODE_HEIGHT, NODE_WIDTH } from "../workAtlasLayout";
import type {
  AtlasFramingBounds,
  AtlasPosition,
  AtlasTreeAnchor,
  AtlasView,
} from "../workAtlasLayout";
import {
  ATLAS_EDGE_CLEARANCE,
  INITIAL_ATLAS_VIEW,
  WHEEL_ZOOM_FACTOR,
  centerOnWorldPoint,
  clampViewToBounds,
  fitWholeAtlas,
  initialAtlasView,
  panBy,
  safeAreaCenter,
  scaleAroundPoint,
} from "./atlasViewport";
import type { AtlasViewportSize } from "./atlasViewport";

interface UseAtlasViewportArgs {
  readonly inspectorOpen: boolean;
  readonly layoutReady: boolean;
  readonly stageRef: RefObject<HTMLElement | null>;
  readonly bounds: AtlasFramingBounds | null;
  readonly anchors: readonly AtlasTreeAnchor[];
  readonly positions: ReadonlyMap<string, AtlasPosition>;
  readonly selectedTaskId: string | null;
  /**
   * Anything that should re-frame the automatic camera: the workspace scope and
   * the status filter. A change means "show me this new set", so the frame is
   * recomputed even though the stage itself did not resize.
   */
  readonly scopeKey: string;
}

interface AtlasViewport {
  readonly view: AtlasView;
  readonly setView: Dispatch<SetStateAction<AtlasView>>;
  readonly viewport: AtlasViewportSize;
  readonly zoomPercent: number;
  readonly animating: boolean;
  readonly cancelCameraAnimation: () => void;
  readonly fit: () => void;
  readonly focusSelected: () => void;
  readonly revealView: (next: AtlasView) => void;
  readonly restoreCamera: (saved: AtlasView) => void;
  readonly resetZoom: () => void;
  readonly zoomTo: (resolve: (scale: number) => number) => void;
  /** Smoothly pan/zoom so one world point is centered at `scale`. */
  readonly flyTo: (worldX: number, worldY: number, scale?: number) => void;
}

const CAMERA_ANIM_MS = 180;

function reducedMotion(): boolean {
  return (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

export function useAtlasViewport({
  inspectorOpen, layoutReady,
  stageRef,
  bounds,
  anchors,
  positions,
  selectedTaskId,
  scopeKey,
}: UseAtlasViewportArgs): AtlasViewport {
  const [view, setViewState] = useState<AtlasView>(INITIAL_ATLAS_VIEW);
  const [viewport, setViewport] = useState<AtlasViewportSize>({ width: 0, height: 0 });
  const [animating, setAnimating] = useState(false);
  const animTimerRef = useRef<number | null>(null);
  /** Stage size the last automatic frame was computed for. */
  const framedSizeRef = useRef<AtlasViewportSize | null>(null);
  /** Set once a gesture owns the camera, so a resize cannot take it back. */
  const gestureCameraRef = useRef(false);
  const previousSplit = useRef(false);
  const scopeKeyRef = useRef(scopeKey);
  /** The camera before the split opened, so closing can put it back. */
  const cameraBeforeSplitRef = useRef<AtlasView | null>(null);
  /** Set when the camera changes inside the split; then closing keeps the new
      frame instead of restoring the pre-split one. */
  const splitCameraTouchedRef = useRef(false);
  const viewRef = useRef(view);
  viewRef.current = view;

  const cancelCameraAnimation = useCallback(() => {
    if (animTimerRef.current !== null) {
      window.clearTimeout(animTimerRef.current);
      animTimerRef.current = null;
    }
    setAnimating(false);
  }, []);

  const animateCamera = useCallback(() => {
    if (reducedMotion()) {
      cancelCameraAnimation();
      return;
    }
    if (animTimerRef.current !== null) {
      window.clearTimeout(animTimerRef.current);
    }
    setAnimating(true);
    animTimerRef.current = window.setTimeout(() => {
      animTimerRef.current = null;
      setAnimating(false);
    }, CAMERA_ANIM_MS);
  }, [cancelCameraAnimation]);

  useEffect(
    () => () => {
      if (animTimerRef.current !== null) {
        window.clearTimeout(animTimerRef.current);
      }
    },
    [],
  );

  /**
   * The public setter: every call from outside this hook is a pan, a zoom, or
   * a minimap jump. Direct gestures cancel any in-flight programmatic camera
   * transition so pointer/wheel stays 1:1 immediate.
   */
  const setView = useCallback<Dispatch<SetStateAction<AtlasView>>>(
    (update) => {
      cancelCameraAnimation();
      gestureCameraRef.current = true;
      if (previousSplit.current) splitCameraTouchedRef.current = true;
      setViewState(previous => {
        const next = typeof update === "function" ? update(previous) : update;
        return bounds && viewport.width && viewport.height ? clampViewToBounds(next, bounds, viewport) : next;
      });
    },
    [bounds, cancelCameraAnimation, viewport],
  );

  const restoreCamera = useCallback((saved: AtlasView) => {
    animateCamera();
    gestureCameraRef.current = true;
    setViewState(saved);
  }, [animateCamera]);

  // Revealing an already selected card does not override the saved user camera.
  const revealView = useCallback((next: AtlasView) => {
    animateCamera();
    setViewState(bounds ? clampViewToBounds(next, bounds, viewport) : next);
  }, [animateCamera, bounds, viewport]);

  const fit = useCallback(() => {
    const element = stageRef.current;
    if (!element || bounds === null) return;
    const width = element.clientWidth;
    const height = element.clientHeight;
    if (width <= 0 || height <= 0) return;
    /* Fit re-establishes the automatic frame, so later stage resizes keep
       following instead of freezing the board at this width. */
    gestureCameraRef.current = false;
    if (previousSplit.current) splitCameraTouchedRef.current = true;
    framedSizeRef.current = { width, height };
    animateCamera();
    setViewState(fitWholeAtlas(width, height, bounds));
  }, [animateCamera, bounds, stageRef]);

  const focusSelected = useCallback(() => {
    const element = stageRef.current;
    if (!element || selectedTaskId === null) return;
    const position = positions.get(selectedTaskId);
    if (!position) return;
    const width = element.clientWidth;
    const height = element.clientHeight;
    // A hidden board has no geometry; centering against zero would write a
    // meaningless camera that is still in effect when the Board is shown.
    if (width <= 0 || height <= 0) return;
    animateCamera();
    gestureCameraRef.current = true;
    if (previousSplit.current) splitCameraTouchedRef.current = true;
    setViewState((previous) =>
      centerOnWorldPoint(
        previous,
        position.x + NODE_WIDTH / 2,
        position.y + NODE_HEIGHT / 2,
        width,
        height,
      ),
    );
  }, [animateCamera, positions, selectedTaskId, stageRef]);

  /** Zoom around the usable viewport safe-area center; `resolve` receives current scale. */
  const zoomTo = useCallback(
    (resolve: (scale: number) => number) => {
      const element = stageRef.current;
      if (!element) return;
      const anchor = safeAreaCenter({
        width: element.clientWidth,
        height: element.clientHeight,
      });
      animateCamera();
      gestureCameraRef.current = true;
      if (previousSplit.current) splitCameraTouchedRef.current = true;
      setViewState((previous) =>
        scaleAroundPoint(previous, anchor.x, anchor.y, resolve(previous.scale)),
      );
    },
    [animateCamera, stageRef],
  );

  const resetZoom = useCallback(() => zoomTo(() => 1), [zoomTo]);

  /**
   * Fly-to: one animated camera move, owned by the canvas via CSS transitions
   * on the world transform. Records the gesture camera so a stage resize will
   * not undo the operator's chosen frame.
   */
  const flyTo = useCallback(
    (worldX: number, worldY: number, targetScale?: number) => {
      const element = stageRef.current;
      if (!element) return;
      const width = element.clientWidth;
      const height = element.clientHeight;
      if (width <= 0 || height <= 0) return;
      animateCamera();
      gestureCameraRef.current = true;
      setViewState((previous) => {
        const scale = targetScale ?? previous.scale;
        return {
          scale,
          panX: width / 2 - worldX * scale,
          panY: height / 2 - worldY * scale,
        };
      });
    },
    [animateCamera, stageRef],
  );

  /**
   * A scope or filter change re-frames immediately. It is not a resize, so
   * `framedSizeRef` would otherwise short-circuit the frame effect and strand
   * the camera on the previous set of cards; and it is not a gesture, so the
   * user's pan is over the moment the set changes.
   */
  useLayoutEffect(() => {
    if (scopeKeyRef.current === scopeKey) {
      return;
    }
    scopeKeyRef.current = scopeKey;
    gestureCameraRef.current = false;
    if (previousSplit.current) splitCameraTouchedRef.current = true;
    const element = stageRef.current;
    const width = element?.clientWidth ?? 0;
    const height = element?.clientHeight ?? 0;
    if (!layoutReady || bounds === null || width <= 0 || height <= 0) {
      framedSizeRef.current = null;
      return;
    }
    framedSizeRef.current = { width, height };
    setViewState(inspectorOpen ? fitWholeAtlas(width, height, bounds) : initialAtlasView(width, height, bounds, anchors, positions));
  }, [anchors, bounds, positions, scopeKey, stageRef, inspectorOpen, layoutReady]);
  useLayoutEffect(() => {
    const element = stageRef.current;
    if (!element) return;
    const update = (): void => {
      setViewport({ width: element.clientWidth, height: element.clientHeight });
    };
    update();
    if (typeof ResizeObserver === "undefined") {
      window.addEventListener("resize", update);
      return () => window.removeEventListener("resize", update);
    }
    const observer = new ResizeObserver(update);
    observer.observe(element);
    return () => observer.disconnect();
  }, [stageRef]);

  useEffect(() => {
    const element = stageRef.current;
    if (!element) return;
    const onWheel = (event: WheelEvent): void => {
      if (element.classList.contains("atlas-stage-compact")) return;
      event.preventDefault();
      if (event.ctrlKey || event.metaKey) {
        const rect = element.getBoundingClientRect();
        const pointerX = event.clientX - rect.left;
        const pointerY = event.clientY - rect.top;
        const factor = event.deltaY < 0 ? WHEEL_ZOOM_FACTOR : 1 / WHEEL_ZOOM_FACTOR;
        setView((previous) =>
          scaleAroundPoint(previous, pointerX, pointerY, previous.scale * factor),
        );
        return;
      }
      if (event.shiftKey) {
        const delta = event.deltaY !== 0 ? event.deltaY : event.deltaX;
        setView((previous) => panBy(previous, -delta, 0));
        return;
      }
      // Trackpads report both axes at once: glide on both so diagonal pans feel native.
      setView((previous) => panBy(previous, -event.deltaX, -event.deltaY));
    };
    element.addEventListener("wheel", onWheel, { passive: false });
    return () => element.removeEventListener("wheel", onWheel);
  }, [setView, stageRef]);

  // A desktop split owns its opening frame. Read the actual stage here so the
  // first paint does not use the old width while ResizeObserver catches up.
  //
  // Opening and closing are each one camera move: opening fits the narrower
  // stage, and closing puts back the camera that was there before it — unless
  // the operator moved the camera inside the split, which is then respected.
  useLayoutEffect(() => {
    if (!layoutReady || !bounds) return;
    const width = stageRef.current?.clientWidth ?? 0;
    const height = stageRef.current?.clientHeight ?? 0;
    if (!width || !height) return;
    const previous = framedSizeRef.current;
    const opening = inspectorOpen && !previousSplit.current;
    const closing = !inspectorOpen && previousSplit.current;
    previousSplit.current = inspectorOpen;
    if (!opening && !closing && previous?.width === width && previous.height === height) return;
    framedSizeRef.current = { width, height };
    if (opening) {
      /* The pre-split camera belongs to the operator: capture it before the fit
         overwrites the view. A split that is open on the very first frame has no
         earlier frame to return to, so it falls back to the normal first frame. */
      cameraBeforeSplitRef.current = previous === null ? null : viewRef.current;
      splitCameraTouchedRef.current = false;
      gestureCameraRef.current = false;
      if (previous) animateCamera();
      setViewState(fitWholeAtlas(width, height, bounds));
      return;
    }
    if (closing) {
      const saved = cameraBeforeSplitRef.current;
      cameraBeforeSplitRef.current = null;
      const touched = splitCameraTouchedRef.current;
      splitCameraTouchedRef.current = false;
      if (!touched && saved !== null) {
        animateCamera();
        setViewState(saved);
      } else if (touched || (previous && gestureCameraRef.current)) {
        /* The operator chose this frame inside the split: widen the stage and
           keep it, only nudging cards that would otherwise leave the viewport. */
        setViewState(view => clampViewToBounds(view, bounds, { width, height }, ATLAS_EDGE_CLEARANCE));
      } else {
        setViewState(initialAtlasView(width, height, bounds, anchors, positions));
      }
      return;
    }
    if (inspectorOpen) {
      gestureCameraRef.current = false;
      animateCamera();
      setViewState(fitWholeAtlas(width, height, bounds));
    } else if (previous && gestureCameraRef.current) {
      setViewState(view => clampViewToBounds(view, bounds, { width, height }, ATLAS_EDGE_CLEARANCE));
    } else {
      setViewState(initialAtlasView(width, height, bounds, anchors, positions));
    }
  }, [anchors, bounds, positions, inspectorOpen, layoutReady, stageRef, viewport, animateCamera]);

  const zoomPercent = Math.round(view.scale * 100);

  return useMemo(
    () => ({
      view,
      setView,
      viewport,
      zoomPercent,
      animating,
      cancelCameraAnimation,
      fit,
      focusSelected,
      restoreCamera,
      revealView,
      resetZoom,
      zoomTo,
      flyTo,
    }),
    [animating, cancelCameraAnimation, fit, flyTo, focusSelected, restoreCamera, revealView, resetZoom, setView, view, viewport, zoomPercent, zoomTo],
  );
}
