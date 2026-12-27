import { PanelLeft, PanelRight, Minus, ChevronDown } from "lucide-react";
import { useEffect, useLayoutEffect, useState, useRef, type KeyboardEventHandler, type ReactNode, type RefObject } from "react";
import { flushSync } from "react-dom";
import { PanelHeader } from "../../shared/ui/PanelLayout";
import { isPlainKey } from "../../shared/ui/isPlainKey";

/** Shared focus and dismissal for non-modal drawers and the full-stage document reader. */
export function WorkspaceDrawer({ label, header, reader, actions, children, onClose, fallbackRef, onReturn, onStep, onKeyDown, guardClose = false, page = false, className = "" }: {
  label: string;
  header: ReactNode;
  reader?: { task: string | null; readOnly?: boolean };
  actions?: ReactNode;
  children: ReactNode;
  onClose: () => void;
  onReturn?: () => void;
  fallbackRef?: RefObject<HTMLElement | null>;
  onKeyDown?: KeyboardEventHandler<HTMLElement>;
  onStep?: (delta: number) => void;
  className?: string;
  guardClose?: boolean;
  page?: boolean;
}) {
  const panel = useRef<HTMLElement>(null);
  const [left, setLeft] = useState(false);
  const [folded, setFolded] = useState(false);
  useLayoutEffect(() => { if (reader?.task) setFolded(false); }, [reader?.task]);
  const fallback = useRef(fallbackRef);
  fallback.current = fallbackRef;
  const returnFocus = useRef(onReturn);
  returnFocus.current = onReturn;
  const close = useRef(onClose);
  const dismissRef = useRef(onClose);
  const pending = useRef<ViewTransition | null>(null);
  // Snapshot the old drawer only. Focus and state change in the update, not on animation end.
  function dismiss() {
    const node = panel.current;
    if (!node || guardClose || page || !document.startViewTransition ||
        !window.matchMedia?.("(prefers-reduced-motion: no-preference)").matches ||
        !CSS.supports("selector(:active-view-transition-type(drawer))")) {
      onClose();
      return;
    }
    if (pending.current) {
      pending.current.skipTransition();
      return;
    }
    node.style.viewTransitionName = left ? "drawer-left" : "drawer-right";
    const transition = document.startViewTransition({ types: ["drawer"], update: () => {
      node.style.removeProperty("view-transition-name");
      if (node === panel.current && node.isConnected) flushSync(close.current);
    } });
    pending.current = transition;
    void transition.ready.catch(() => {});
    void transition.finished.finally(() => { pending.current = null; });
  }
  close.current = onClose;
  dismissRef.current = dismiss;
  useEffect(() => {
    const root = panel.current!;
    root.focus({ preventScroll: true });
    function escape(event: KeyboardEvent) {
      if (event.key !== "Escape" || event.defaultPrevented || event.isComposing ||
          document.querySelector('[role="menu"], [aria-modal="true"]')) return;
      event.preventDefault();
      dismissRef.current();
    }
    document.addEventListener("keydown", escape);
    return () => {
      document.removeEventListener("keydown", escape);
      if (document.activeElement === document.body) {
        if (returnFocus.current) { returnFocus.current(); return; }
        const target = fallback.current?.current;
        if (target?.isConnected && !target.closest("[inert]")) target.focus({ preventScroll: true });
        // Mobile moves Chat and Documents into Settings, hiding their desktop triggers.
        if (document.activeElement === document.body) {
          document.querySelector<HTMLElement>(".workspace-settings-trigger")?.focus({ preventScroll: true });
        }
      }
    };
  }, []);
  return <section ref={panel} role={page ? "region" : "dialog"} tabIndex={-1} aria-label={label}
    data-left={left || undefined} data-folded={folded || undefined} data-read-only={reader?.readOnly || undefined}
    className={`bench ${page ? "workspace-page" : "workspace-drawer"} ${className}`}
    onKeyDown={event => {
      if (!event.currentTarget.contains(event.target as Node)) return;
      if (folded) return;
      onKeyDown?.(event);
      if (!onStep || !isPlainKey(event) || (event.target as HTMLElement).closest('input,textarea,select,[contenteditable=true],[role=menu]')) return;
      const key = event.key.toLowerCase();
      if (["j", "k", "arrowup", "arrowdown"].includes(key)) {
        event.preventDefault();
        if (!(event.target as HTMLElement).closest(".bench-bar")) event.currentTarget.focus({ preventScroll: true });
        onStep(key === "j" || key === "arrowdown" ? 1 : -1);
      }
    }}>
    <PanelHeader actions={<>{actions}{reader && !folded && <button className="bench-close dock-side" type="button"
      aria-label={left ? `Move ${label} right` : `Move ${label} left`} title={left ? `Move ${label} right` : `Move ${label} left`}
      onClick={() => setLeft(!left)}>{left ? <PanelRight size={15} /> : <PanelLeft size={15} />}</button>}{reader && <button type="button" className="bench-close" onClick={() => { setFolded(!folded); if (!folded) onReturn?.(); }}
      aria-label={folded ? `Restore ${label}` : `Minimize ${label}`} title={folded ? `Restore ${label}` : `Minimize ${label}`} aria-expanded={!folded}>
      {folded ? <ChevronDown size={16} /> : <Minus size={16} />}</button>}</>} onClose={dismiss}>
      {reader ? <div className="dock-reader-title">
        {folded ? <button type="button" className="dock-resume" onClick={() => setFolded(false)}>{label}{reader.task && ` · #${reader.task.slice(-6)}`}</button> : header}
      </div> : header}
    </PanelHeader>
    {children}
  </section>;
}
