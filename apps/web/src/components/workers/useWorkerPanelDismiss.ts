import { useEffectEvent, useLayoutEffect, useRef, type RefObject } from "react";

/** Escape dismisses only the inline tool. Refreshes and edits are not dismissals. */
export function useWorkerPanelDismiss(panel: RefObject<HTMLElement | null>, onClose: () => void) {
  const close = useEffectEvent(onClose);
  const opener = useRef(document.activeElement);
  useLayoutEffect(() => {
    const root = panel.current;
    const source = opener.current;
    function escape(event: KeyboardEvent) {
      if (event.key !== "Escape" || event.defaultPrevented || event.isComposing) return;
      // Pairing leaves the inventory mounted; nested dialogs own their own Escape.
      if (!root || root.closest('[hidden], [inert], [aria-hidden="true"]')) return;
      if (event.target instanceof Element && event.target.closest('[role="dialog"], [role="menu"]') !== root.closest('[role="dialog"]')) return;
      event.preventDefault();
      event.stopPropagation();
      close();
    }
    document.addEventListener("keydown", escape, true);
    return () => {
      document.removeEventListener("keydown", escape, true);
      // Restore before removal, otherwise the outer dialog can reclaim focus.
      if (!(source instanceof HTMLElement) || !source.isConnected) return;
      // The tool can scroll its opener out of the independently scrolling detail pane.
      if (root?.contains(document.activeElement)) source.focus();
      // Pairing hides its opener until the commit finishes. Do not steal focus
      // from another control if the user switched tools instead of closing.
      queueMicrotask(() => {
        if (source.isConnected && (document.activeElement === document.body || document.activeElement === source.closest('[role="dialog"]'))) {
          source.focus({ preventScroll: true });
        }
      });
    };
  }, [panel]);
}
