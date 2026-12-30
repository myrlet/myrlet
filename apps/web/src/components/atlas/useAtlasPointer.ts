/**
 * Board pointer gestures: canvas panning and card dragging.
 *
 * A pointer press on empty canvas pans; a press on a card becomes a drag only
 * after the shared threshold, so a click still selects. Card drags are written
 * to storage once, at drag end, never during the gesture.
 */

import { useCallback, useEffect, useRef, useState } from "react";
import type { PointerEvent as ReactPointerEvent, RefObject } from "react";

import type { AtlasPosition, AtlasView } from "../workAtlasLayout";
import type { AtlasOffsets } from "./atlasOffsets";
import { DRAG_THRESHOLD, panBy, scaleAroundPoint, settleOffset } from "./atlasViewport";

type DragState =
  | {
      mode: "canvas";
      pointerId: number;
      startX: number;
      startY: number;
      startPanX: number;
      startPanY: number;
      moved: boolean;
    }
  | {
      mode: "node";
      pointerId: number;
      taskId: string;
      startX: number;
      startY: number;
      initial: AtlasOffsets;
      scale: number;
      active: boolean;
      latestClientX: number;
      latestClientY: number;
      frame: number | null;
    };

interface UseAtlasPointerArgs {
  readonly stageRef: RefObject<HTMLElement | null>;
  readonly view: AtlasView;
  readonly setView: (update: (previous: AtlasView) => AtlasView) => void;
  /** Deterministic layout positions: drag settling is measured from these. */
  readonly basePositions: ReadonlyMap<string, AtlasPosition>;
  readonly offsetsRef: { current: AtlasOffsets };
  readonly setOffsets: (next: AtlasOffsets) => void;
  readonly saveOffsets: (next: AtlasOffsets) => void;
  readonly onClearSelection: () => void;
}

interface AtlasPointerState {
  readonly panning: boolean;
  readonly nodeDragId: string | null;
  readonly handlePointerDown: (event: ReactPointerEvent<HTMLElement>) => void;
  readonly handlePointerMove: (event: ReactPointerEvent<HTMLElement>) => void;
  readonly finishDrag: (event: ReactPointerEvent<HTMLElement>, commit: boolean) => void;
}

export function useAtlasPointer({
  stageRef,
  view,
  setView,
  basePositions,
  offsetsRef,
  setOffsets,
  saveOffsets,
  onClearSelection,
}: UseAtlasPointerArgs): AtlasPointerState {
  const [panning, setPanning] = useState(false);
  const [nodeDragId, setNodeDragId] = useState<string | null>(null);
  const dragRef = useRef<DragState | null>(null);

  // Two contacts take over an uncommitted card drag. Use incremental
  // midpoints so lifting either finger continues as an ordinary pan.
  const touches = useRef(new Map<number, AtlasPosition>());
  const handlePointerDown = (event: ReactPointerEvent<HTMLElement>): void => {
    if (event.button !== 0) return;
    if (event.pointerType === "touch" && touches.current.size === 1) {
      const [first] = touches.current.keys();
      const drag = dragRef.current;
      if (drag?.mode === "node") {
        if (drag.frame !== null) cancelAnimationFrame(drag.frame);
        if (drag.active) setOffsets(drag.initial);
        setNodeDragId(null);
      }
      touches.current.set(event.pointerId, { x: event.clientX, y: event.clientY });
      event.currentTarget.setPointerCapture(first);
      event.currentTarget.setPointerCapture(event.pointerId);
      dragRef.current = { mode: "canvas", pointerId: first, startX: 0, startY: 0,
        startPanX: view.panX, startPanY: view.panY, moved: true };
      setPanning(true);
      return;
    }
    if (event.isPrimary === false) return;
    const target = event.target as HTMLElement;
    if (
      target.closest(
        "button:not(.triage-open), a, .atlas-cluster, .atlas-group-head, .status-pill-layer, .atlas-minimap, .atlas-zoom",
      )
    ) {
      return;
    }
    if (event.pointerType === "touch") touches.current.set(event.pointerId, { x: event.clientX, y: event.clientY });
    const nodeElement = target.closest<HTMLElement>(".atlas-node");
    const taskId = nodeElement?.dataset.taskId;
    if (taskId) {
      dragRef.current = {
        mode: "node",
        pointerId: event.pointerId,
        taskId,
        startX: event.clientX,
        startY: event.clientY,
        initial: offsetsRef.current,
        scale: view.scale,
        active: false,
        latestClientX: event.clientX,
        latestClientY: event.clientY,
        frame: null,
      };
      return;
    }
    dragRef.current = {
      mode: "canvas",
      pointerId: event.pointerId,
      startX: event.clientX,
      startY: event.clientY,
      startPanX: view.panX,
      startPanY: view.panY,
      moved: false,
    };
    event.currentTarget.setPointerCapture(event.pointerId);
    setPanning(true);
  };

  const applyNodeDrag = (drag: Extract<DragState, { mode: "node" }>): void => {
    const rawX = drag.latestClientX - drag.startX;
    const rawY = drag.latestClientY - drag.startY;
    const start = drag.initial[drag.taskId] ?? { x: 0, y: 0 };
    setOffsets({
      ...offsetsRef.current,
      [drag.taskId]: {
        x: start.x + rawX / drag.scale,
        y: start.y + rawY / drag.scale,
      },
    });
  };

  const scheduleNodeDrag = (drag: Extract<DragState, { mode: "node" }>): void => {
    if (drag.frame !== null) return;
    drag.frame = window.requestAnimationFrame(() => {
      drag.frame = null;
      if (dragRef.current === drag) applyNodeDrag(drag);
    });
  };

  const handlePointerMove = (event: ReactPointerEvent<HTMLElement>): void => {
    const points = touches.current;
    const point = points.get(event.pointerId);
    if (point) {
      const dx = event.clientX - point.x, dy = event.clientY - point.y;
      if (points.size === 2) {
        const [a, b] = points.values();
        const rect = event.currentTarget.getBoundingClientRect();
        const x = (a.x + b.x) / 2 - rect.left, y = (a.y + b.y) / 2 - rect.top;
        const distance = Math.max(1, Math.hypot(a.x - b.x, a.y - b.y));
        point.x = event.clientX;
        point.y = event.clientY;
        const ratio = Math.hypot(a.x - b.x, a.y - b.y) / distance;
        setView(previous => panBy(scaleAroundPoint(previous, x, y, previous.scale * ratio), dx / 2, dy / 2));
        return;
      }
      point.x = event.clientX;
      point.y = event.clientY;
    }
    const drag = dragRef.current;
    if (!drag || drag.pointerId !== event.pointerId) return;
    const rawX = event.clientX - drag.startX;
    const rawY = event.clientY - drag.startY;
    if (drag.mode === "canvas") {
      if (!drag.moved && Math.hypot(rawX, rawY) <= DRAG_THRESHOLD) return;
      // Consume only the distance since the last sample. A wheel gesture
      // between moves (or just before release) may have changed the camera.
      drag.moved = true;
      drag.startX = event.clientX;
      drag.startY = event.clientY;
      if (rawX || rawY) setView(previous => panBy(previous, rawX, rawY));
      return;
    }
    if (!drag.active) {
      if (Math.hypot(rawX, rawY) <= DRAG_THRESHOLD) return;
      drag.active = true;
      setNodeDragId(drag.taskId);
      stageRef.current?.setPointerCapture(event.pointerId);
    }
    drag.latestClientX = event.clientX;
    drag.latestClientY = event.clientY;
    scheduleNodeDrag(drag);
  };

  const releaseCapture = (pointerId: number): void => {
    if (stageRef.current?.hasPointerCapture(pointerId)) {
      stageRef.current.releasePointerCapture(pointerId);
    }
  };

  const cancelDrag = useCallback(() => {
    touches.current.clear();
    const drag = dragRef.current;
    if (!drag) return;
    dragRef.current = null;
    if (drag.mode === "node") {
      if (drag.frame !== null) cancelAnimationFrame(drag.frame);
      if (drag.active) setOffsets(drag.initial);
      setNodeDragId(null);
    } else {
      setPanning(false);
      if (drag.moved) setView(previous => ({ ...previous, panX: drag.startPanX, panY: drag.startPanY }));
    }
    // Keep capture through the eventual release after Escape. Releasing it
    // early would deliver a click to the card under a short cancelled drag.
    // The browser releases capture automatically on pointerup/pointercancel.
  }, [setOffsets, setView]);

  useEffect(() => {
    if (!panning && !nodeDragId) return;
    const escape = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.isComposing || !dragRef.current) return;
      event.preventDefault();
      cancelDrag();
    };
    window.addEventListener("keydown", escape, true);
    window.addEventListener("blur", cancelDrag);
    return () => {
      window.removeEventListener("keydown", escape, true);
      window.removeEventListener("blur", cancelDrag);
    };
  }, [cancelDrag, nodeDragId, panning]);

  const finishDrag = (event: ReactPointerEvent<HTMLElement>, commit: boolean): void => {
    const drag = dragRef.current;
    if (touches.current.delete(event.pointerId) && touches.current.size && drag?.mode === "canvas") {
      const [[pointerId, point]] = touches.current;
      dragRef.current = { ...drag, pointerId, startX: point.x, startY: point.y,
        startPanX: view.panX, startPanY: view.panY };
      return;
    }
    if (!drag || drag.pointerId !== event.pointerId) return;
    if (!commit) return cancelDrag();
    // A coalesced stream can deliver the final coordinates only on release.
    if (drag.mode === "canvas") handlePointerMove(event);
    if (drag.mode === "node" && drag.frame !== null) {
      window.cancelAnimationFrame(drag.frame);
      drag.frame = null;
    }
    dragRef.current = null;
    setPanning(false);
    releaseCapture(event.pointerId);
    if (drag.mode === "canvas") {
      if (!drag.moved) onClearSelection();
      return;
    }
    setNodeDragId(null);
    if (!drag.active) return;
    drag.latestClientX = event.clientX;
    drag.latestClientY = event.clientY;
    applyNodeDrag(drag);
    const base = basePositions.get(drag.taskId);
    const offset = offsetsRef.current[drag.taskId];
    if (!base || !offset) return;
    const next = { ...offsetsRef.current, [drag.taskId]: settleOffset(base, offset) };
    saveOffsets(next);
  };

  useEffect(
    () => () => {
      const drag = dragRef.current;
      if (drag?.mode === "node" && drag.frame !== null) {
        window.cancelAnimationFrame(drag.frame);
      }
    },
    [],
  );

  return { panning, nodeDragId, handlePointerDown, handlePointerMove, finishDrag };
}
