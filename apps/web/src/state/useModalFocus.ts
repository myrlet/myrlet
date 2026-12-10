/**
 * Focus containment for the modal surfaces (the Workers drawer and the
 * Capabilities panel).
 *
 * Opening remembers the element that had focus, moves focus to the panel (or a
 * nominated initial control), keeps Tab inside the panel, and on close returns
 * focus to the remembered opener when it is still mounted. When that opener came
 * from a surface that has since closed, the owner's `fallbackRef` takes the focus
 * instead of dropping it on `body` or a detached node.
 */

import { useCallback, useEffect, useRef } from "react";
import type { KeyboardEvent as ReactKeyboardEvent, RefObject } from "react";

const FOCUSABLE_SELECTOR = [
  "a[href]",
  "button:not([disabled])",
  "details > summary:first-of-type",
  "input:not([disabled])",
  "select:not([disabled])",
  "textarea:not([disabled])",
  '[tabindex]:not([tabindex="-1"])',
].join(", ");

function focusableWithin(panel: HTMLElement): HTMLElement[] {
  return Array.from(panel.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)).filter(
    (node) =>
      node.tabIndex >= 0 &&
      !node.closest("[inert], [hidden], [aria-hidden=true], details:not([open]) > :not(summary)"),
  );
}

function restorable(element: Element | null, panel: HTMLElement | null): HTMLElement | null {
  if (!(element instanceof HTMLElement) || element === document.body) {
    return null;
  }
  if (!element.isConnected) {
    return null;
  }
  return panel?.contains(element) ? null : element;
}

export interface UseModalFocusOptions {
  readonly open: boolean;
  readonly trapTab?: boolean;
  /** Focused on open instead of the panel itself (e.g. a search field). */
  readonly initialFocusRef?: RefObject<HTMLElement | null>;
  /** Explicit return target for a surface also opened by a global shortcut. */
  readonly returnFocusRef?: RefObject<HTMLElement | null>;
  /** Focused on close when the recorded opener is gone. */
  readonly fallbackRef?: RefObject<HTMLElement | null>;
}

export function trapTabKeyDown(
  panel: HTMLElement | null,
  event: ReactKeyboardEvent<HTMLElement>,
): void {
  if (event.key !== "Tab" || event.defaultPrevented || !panel) {
    return;
  }
  const focusable = focusableWithin(panel);
  if (focusable.length === 0) {
    event.preventDefault();
    panel.focus();
    return;
  }
  const first = focusable[0];
  const last = focusable[focusable.length - 1];
  const active = document.activeElement;
  const outside = !(active instanceof Node) || !panel.contains(active);
  if (event.shiftKey) {
    if (active === first || active === panel || outside) {
      event.preventDefault();
      last.focus();
    }
    return;
  }
  if (active === last || active === panel || outside) {
    event.preventDefault();
    first.focus();
  }
}

export function useModalFocus<T extends HTMLElement = HTMLElement>({
  open,
  trapTab = true,
  initialFocusRef,
  fallbackRef,
  returnFocusRef,
}: UseModalFocusOptions) {
  const panelRef = useRef<T | null>(null);
  const openerRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    if (!open) {
      return;
    }
    // A dismissed opener may no longer be mounted when focus returns.
    const panel = panelRef.current;
    openerRef.current = restorable(document.activeElement, panel);
    const initial = initialFocusRef?.current ?? panel;
    initial?.focus();
    return () => {
      const recorded = openerRef.current;
      openerRef.current = null;
      if (!trapTab && document.activeElement !== document.body &&
        !panel?.contains(document.activeElement)) return;
      const target =
        (returnFocusRef?.current?.isConnected ? returnFocusRef.current : null) ??
        (recorded?.isConnected ? recorded : null) ??
        (fallbackRef?.current?.isConnected ? fallbackRef.current : null);
      target?.focus();
    };
  }, [fallbackRef, initialFocusRef, open, returnFocusRef, trapTab]);

  /** Wrap Tab at both ends so focus never leaves the modal panel. */
  const onKeyDown = useCallback((event: ReactKeyboardEvent<HTMLElement>) => {
    if (!trapTab) {
      return;
    }
    trapTabKeyDown(panelRef.current, event);
  }, [trapTab]);

  return { panelRef, onKeyDown };
}
