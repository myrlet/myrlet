/**
 * Inspector lifecycle for the Work Atlas workspace.
 *
 * Owns whether the Inspector is open, its peek width, its expanded workbench
 * mode, and the narrow-sheet behaviour (sibling scrim, inert background, focus
 * return). Pointer and keyboard resizing live here too, including cleanup when
 * a drag is cancelled or the workspace unmounts.
 *
 * The panel is an overlay at every width: it never squeezes the Board or List
 * it is inspecting, and it sits below the unified filter bar so the filter
 * controls stay clickable.
 */

import { useCallback, useEffect, useRef, useState } from "react";
import type {
  KeyboardEvent as ReactKeyboardEvent,
  PointerEvent as ReactPointerEvent,
  RefObject,
} from "react";

export const INSPECTOR_MIN_WIDTH = 360;
export const INSPECTOR_MAX_WIDTH = 620;
const DEFAULT_INSPECTOR_WIDTH = 420;

interface UseInspectorPanelOptions {
  /** The workspace body that goes inert behind the narrow sheet. */
  readonly backgroundRef: RefObject<HTMLElement | null>;
  /**
   * The rest of the workspace shell (chrome) that must also be inert
   * while the expanded workbench is a modal. Without these, keyboard focus can
   * leave the advertised `aria-modal` dialog for the header controls.
   */
  readonly extraBackgroundRefs?: readonly RefObject<HTMLElement | null>[];
  /**
   * Where a keyboard-opened detail panel returns focus on close. The Task
   * finder unmounts in the same commit that opens the detail, so its own List
   * trigger is the stable source until the panel closes.
   */
  readonly detailReturnFocusRef?: RefObject<HTMLElement | null>;
}

export function useInspectorPanel({
  backgroundRef,
  extraBackgroundRefs = [],
  detailReturnFocusRef,
}: UseInspectorPanelOptions) {
  const [open, setOpen] = useState(false);
  const [width, setWidth] = useState(DEFAULT_INSPECTOR_WIDTH);
  const [narrow, setNarrow] = useState(false);
  /** Workbench mode: a centered dual-column modal instead of the peek drawer. */
  const [expanded, setExpanded] = useState(false);
  const panelRef = useRef<HTMLDivElement | null>(null);
  const returnFocusRef = useRef<HTMLElement | null>(null);
  const [focusRequest, setFocusRequest] = useState(0);
  const stopResizeRef = useRef<(() => void) | null>(null);

  const reveal = useCallback(() => {
    setExpanded(false);
    setOpen(true);
  }, []);
  const close = useCallback(() => {
    if (focusRequest && !panelRef.current?.contains(document.activeElement)) returnFocusRef.current = null;
    setFocusRequest(0);
    setExpanded(false);
    setOpen(false);
  }, [focusRequest]);
  const toggle = useCallback(() => open ? close() : reveal(), [open, close, reveal]);
  const expand = useCallback(() => setExpanded(true), []);
  const collapse = useCallback(() => {
    setExpanded(false);
  }, []);
  const toggleExpanded = useCallback(() => setExpanded((current) => !current), []);

  /* A deliberate open from the Task finder hands focus to the detail panel so
     its controls are reachable without another Tab; a pointer-opened peek keeps
     focus where the click left it. */
  const focusDetail = useCallback(() => {
    setFocusRequest((current) => current + 1);
  }, []);

  useEffect(() => {
    if (!focusRequest || !open) return;
    returnFocusRef.current = detailReturnFocusRef?.current ?? null;
    panelRef.current?.focus({ preventScroll: true });
  }, [detailReturnFocusRef, focusRequest, open]);

  useEffect(() => {
    if (typeof window.matchMedia !== "function") {
      return;
    }
    const media = window.matchMedia("(max-width: 1024px)");
    const sync = (): void => setNarrow(media.matches);
    sync();
    media.addEventListener("change", sync);
    return () => media.removeEventListener("change", sync);
  }, []);

  useEffect(() => {
    const backgrounds = [backgroundRef, ...extraBackgroundRefs]
      .map((ref) => ref.current)
      .filter((element): element is HTMLElement => element !== null);
    if (backgrounds.length === 0) {
      return;
    }
    if (open && (expanded || narrow)) {
      // Record the real opener (row, Board card, toolbar button) once, before
      // the background goes inert and focus moves into the sheet.
      if (returnFocusRef.current === null) {
        const opener = document.activeElement;
        if (
          opener instanceof HTMLElement &&
          opener !== document.body &&
          !panelRef.current?.contains(opener)
        ) {
          returnFocusRef.current = opener;
        }
      }
      for (const background of backgrounds) background.setAttribute("inert", "");
      panelRef.current?.focus();
      return () => {
        for (const background of backgrounds) background.removeAttribute("inert");
      };
    }
    if (open) {
      // Still open, just wide: keep the opener without stealing focus back.
      return;
    }
    // Closed: the sheet and its inert background are already unmounted, so the
    // real opener can take focus back.
    const target = returnFocusRef.current;
    returnFocusRef.current = null;
    if (target?.isConnected) {
      target.focus();
    }
  }, [backgroundRef, expanded, extraBackgroundRefs, narrow, open]);

  const endResize = useCallback(() => {
    stopResizeRef.current?.();
    stopResizeRef.current = null;
  }, []);

  // A drag never outlives the panel it was resizing.
  useEffect(() => {
    if (!open) {
      endResize();
    }
  }, [endResize, open]);

  useEffect(() => () => stopResizeRef.current?.(), []);

  const beginResize = useCallback(
    (event: ReactPointerEvent<HTMLDivElement>) => {
      event.preventDefault();
      endResize();
      const startX = event.clientX;
      const startWidth = width;
      const onMove = (moveEvent: PointerEvent): void => {
        const next = startWidth + (startX - moveEvent.clientX);
        setWidth(Math.min(INSPECTOR_MAX_WIDTH, Math.max(INSPECTOR_MIN_WIDTH, next)));
      };
      const stop = (): void => {
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", stop);
        window.removeEventListener("pointercancel", stop);
        stopResizeRef.current = null;
      };
      stopResizeRef.current = stop;
      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", stop);
      window.addEventListener("pointercancel", stop);
    },
    [endResize, width],
  );

  const resizeKeyDown = useCallback(
    (event: ReactKeyboardEvent<HTMLDivElement>) => {
      if (event.key === "ArrowLeft") {
        event.preventDefault();
        setWidth((current) => Math.min(INSPECTOR_MAX_WIDTH, current + 16));
      } else if (event.key === "ArrowRight") {
        event.preventDefault();
        setWidth((current) => Math.max(INSPECTOR_MIN_WIDTH, current - 16));
      }
    },
    [],
  );

  return {
    open,
    width,
    narrow,
    expanded,
    panelRef,
    reveal,
    close,
    toggle,
    focusDetail,
    expand,
    collapse,
    toggleExpanded,
    beginResize,
    resizeKeyDown,
  };
}
