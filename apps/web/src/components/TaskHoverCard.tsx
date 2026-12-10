import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from "react";
import { createPortal } from "react-dom";
import type { SnapshotTaskSummary } from "../api/types";
import "./task-hover-card.css";

const ANCHORS = ".atlas-node[data-task-id]:not([data-filtered=out]), .list-panel-row[data-task-id]";
const ANCHOR_GAP = 8;
const VIEWPORT_MARGIN = 10;
const HOVER_OPEN_MS = 250;
const HOVER_CLOSE_MS = 220;
const HOVER_EXIT_MS = 120;
interface CardPosition { left: number; top: number; side: string }
interface TaskHoverCardProps {
  surfaceRef: RefObject<HTMLElement | null>;
  tasks: readonly SnapshotTaskSummary[];
  enabled: boolean;
  onWatchTask: (id: string | null) => void;
  children: (task: SnapshotTaskSummary, dismiss: () => void) => ReactNode;
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max);
}

/**
 * The first side with room wins (right, left, below, above). The fallback picks
 * the roomiest side and clamps it, so a card can never render off-screen.
 */
function positionCard(rect: DOMRect, width: number, height: number): CardPosition {
  const viewportWidth = window.innerWidth;
  const viewportHeight = window.innerHeight;
  const maxLeft = Math.max(VIEWPORT_MARGIN, viewportWidth - width - VIEWPORT_MARGIN);
  const maxTop = Math.max(VIEWPORT_MARGIN, viewportHeight - height - VIEWPORT_MARGIN);
  const rightLeft = rect.right + ANCHOR_GAP;
  const leftLeft = rect.left - ANCHOR_GAP - width;
  const belowTop = rect.bottom + ANCHOR_GAP;
  const aboveTop = rect.top - ANCHOR_GAP - height;
  const alignedTop = clamp(rect.top, VIEWPORT_MARGIN, maxTop);
  const alignedLeft = clamp(rect.left, VIEWPORT_MARGIN, maxLeft);

  if (rightLeft + width <= viewportWidth - VIEWPORT_MARGIN) {
    return { left: rightLeft, top: alignedTop, side: "right" };
  }
  if (leftLeft >= VIEWPORT_MARGIN) {
    return { left: leftLeft, top: alignedTop, side: "left" };
  }
  if (belowTop + height <= viewportHeight - VIEWPORT_MARGIN) {
    return { left: alignedLeft, top: belowTop, side: "below" };
  }
  if (aboveTop >= VIEWPORT_MARGIN) {
    return { left: alignedLeft, top: aboveTop, side: "above" };
  }

  const rightRoom = viewportWidth - VIEWPORT_MARGIN - rightLeft;
  const leftRoom = rect.left - ANCHOR_GAP - VIEWPORT_MARGIN;
  const belowRoom = viewportHeight - VIEWPORT_MARGIN - belowTop;
  const aboveRoom = rect.top - ANCHOR_GAP - VIEWPORT_MARGIN;
  if (rightRoom >= leftRoom && rightRoom >= belowRoom && rightRoom >= aboveRoom) {
    return {
      left: clamp(rightLeft, VIEWPORT_MARGIN, maxLeft),
      top: alignedTop,
      side: "right",
    };
  }
  if (leftRoom >= belowRoom && leftRoom >= aboveRoom) {
    return {
      left: clamp(leftLeft, VIEWPORT_MARGIN, maxLeft),
      top: alignedTop,
      side: "left",
    };
  }
  if (belowRoom >= aboveRoom) {
    return {
      left: alignedLeft,
      top: clamp(belowTop, VIEWPORT_MARGIN, maxTop),
      side: "below",
    };
  }
  return {
    left: alignedLeft,
    top: clamp(aboveTop, VIEWPORT_MARGIN, maxTop),
    side: "above",
  };
}

export function TaskHoverCard({ surfaceRef, tasks, enabled, onWatchTask, children }: TaskHoverCardProps) {
  const [anchor, setAnchor] = useState<HTMLElement | null>(null);
  const [leaving, setLeaving] = useState(false);
  const [position, setPosition] = useState<CardPosition | null>(null);
  const panel = useRef<HTMLDivElement>(null);
  const timer = useRef<number | undefined>(undefined);
  const exitTimer = useRef<number | undefined>(undefined);
  const cancel = useCallback(() => {
    window.clearTimeout(timer.current);
    window.clearTimeout(exitTimer.current);
    setLeaving(false);
  }, []);
  const dismiss = useCallback(() => {
    window.clearTimeout(timer.current);
    window.clearTimeout(exitTimer.current);
    setLeaving(false);
    setAnchor(null);
  }, []);
  const beginFadeOut = useCallback(() => {
    const reduced =
      typeof window !== "undefined" &&
      typeof window.matchMedia === "function" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (reduced) {
      dismiss();
      return;
    }
    setLeaving(true);
    window.clearTimeout(exitTimer.current);
    exitTimer.current = window.setTimeout(() => {
      setLeaving(false);
      setAnchor(null);
    }, HOVER_EXIT_MS);
  }, [dismiss]);
  const scheduleClose = useCallback(() => {
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => {
      if (!panel.current?.querySelector("dialog[open]") && !panel.current?.contains(document.activeElement)) {
        beginFadeOut();
      }
    }, HOVER_CLOSE_MS);
  }, [beginFadeOut]);
  const task = enabled && anchor ? tasks.find(t => t.id === anchor.dataset.taskId) : undefined;
  const id = task?.id ?? null;
  useEffect(() => { onWatchTask(id); return () => onWatchTask(null); }, [id, onWatchTask]);
  useEffect(() => { if (!enabled || (anchor && !id)) dismiss(); }, [enabled, anchor, id, dismiss]);

  useEffect(() => {
    const surface = surfaceRef.current;
    if (!enabled || !surface) return;
    const source = (element: EventTarget | null) => element instanceof Element ? element.closest<HTMLElement>(ANCHORS) : null;
    const over = (e: PointerEvent) => {
      if (e.pointerType !== "mouse" || e.buttons || !window.matchMedia("(hover: hover) and (min-width: 1025px)").matches) return;
      const next = source(e.target);
      if (!next || next === source(e.relatedTarget) || next.closest("[hidden], [inert]")) return;
      cancel();
      timer.current = window.setTimeout(() => { if (next.isConnected && next.matches(":hover")) { setLeaving(false); setAnchor(next); } }, HOVER_OPEN_MS);
    };
    const out = (e: PointerEvent) => {
      if (source(e.target) && source(e.target) !== source(e.relatedTarget)) {
        if (e.relatedTarget instanceof Node && panel.current?.contains(e.relatedTarget)) cancel();
        else scheduleClose();
      }
    };
    const moved = (e: Event) => {
      if (panel.current?.querySelector("dialog[open]") || (e.target instanceof Node && panel.current?.contains(e.target))) return;
      dismiss();
    };
    const escape = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented || !panel.current || panel.current.querySelector("dialog[open]")) return;
      if (e.target instanceof Element && e.target.closest('[role="menu"], [aria-expanded="true"]')) return;
      e.preventDefault(); dismiss();
    };
    surface.addEventListener("pointerover", over);
    surface.addEventListener("pointerout", out);
    surface.addEventListener("pointerdown", dismiss, true);
    window.addEventListener("scroll", moved, true);
    window.addEventListener("wheel", moved, {capture:true, passive:true});
    window.addEventListener("resize", moved);
    document.addEventListener("keydown", escape);
    return () => {
      cancel(); surface.removeEventListener("pointerover", over); surface.removeEventListener("pointerout", out);
      surface.removeEventListener("pointerdown", dismiss, true); window.removeEventListener("scroll", moved, true);
      window.removeEventListener("wheel", moved, true); window.removeEventListener("resize", moved);
      document.removeEventListener("keydown", escape);
    };
  }, [enabled, surfaceRef, cancel, dismiss, scheduleClose]);

  useLayoutEffect(() => {
    const node = panel.current;
    if (!node || !anchor || !id) return;
    const place = () => {
      if (!anchor.isConnected || !anchor.getClientRects().length) { dismiss(); return; }
      setPosition(positionCard(anchor.getBoundingClientRect(), node.offsetWidth, node.offsetHeight));
    };
    place();
    const observer = new ResizeObserver(place);
    observer.observe(node); observer.observe(anchor);
    return () => observer.disconnect();
  }, [anchor, id, dismiss]);

  if (!task || !anchor) return null;
  return createPortal(<div ref={panel} className="task-hover-card" role="region" aria-label="Task peek"
    data-leaving={leaving ? "true" : undefined}
    style={{left:position?.left, top:position?.top, visibility:position ? "visible" : "hidden"}}
    onPointerEnter={cancel} onPointerLeave={scheduleClose} onFocusCapture={cancel}
    onBlurCapture={e => { if (!e.currentTarget.contains(e.relatedTarget) && !e.currentTarget.matches(":hover")) scheduleClose(); }}>
    {children(task, dismiss)}
  </div>, document.body);
}
