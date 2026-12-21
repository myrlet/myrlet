import { useEffect, useRef, type KeyboardEventHandler, type ReactNode, type RefObject } from "react";
import { X } from "lucide-react";
import { isPlainKey } from "../../shared/ui/isPlainKey";

/** Shared focus and dismissal for non-modal drawers and the full-stage document reader. */
export function WorkspaceDrawer({ label, header, actions, children, onClose, fallbackRef, onStep, onKeyDown, page = false, className = "" }: {
  label: string;
  header: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
  onClose: () => void;
  fallbackRef?: RefObject<HTMLElement | null>;
  onKeyDown?: KeyboardEventHandler<HTMLElement>;
  onStep?: (delta: number) => void;
  className?: string;
  page?: boolean;
}) {
  const panel = useRef<HTMLElement>(null);
  const fallback = useRef(fallbackRef);
  fallback.current = fallbackRef;
  const close = useRef(onClose);
  close.current = onClose;
  useEffect(() => {
    const root = panel.current!;
    root.focus({ preventScroll: true });
    function escape(event: KeyboardEvent) {
      if (event.key !== "Escape" || event.defaultPrevented || event.isComposing ||
          document.querySelector('[role="menu"], [aria-modal="true"]')) return;
      event.preventDefault();
      close.current();
    }
    document.addEventListener("keydown", escape);
    return () => {
      document.removeEventListener("keydown", escape);
      if (document.activeElement === document.body) {
        const target = fallback.current?.current;
        const available = target?.isConnected && !target.closest("[inert]") && getComputedStyle(target).visibility !== "hidden";
        (available ? target : document.querySelector<HTMLElement>(".workspace-settings-trigger"))?.focus({ preventScroll: true });
      }
    };
  }, []);
  const Panel = page ? "section" : "aside";
  return <Panel ref={panel} role={page ? "region" : "dialog"} tabIndex={-1} aria-label={label}
    className={`bench ${page ? "workspace-page" : "workspace-drawer"} ${className}`}
    onKeyDown={event => {
      if (!event.currentTarget.contains(event.target as Node)) return;
      onKeyDown?.(event);
      if (!onStep || !isPlainKey(event) || (event.target as HTMLElement).closest('input,textarea,[contenteditable=true],[role=menu]')) return;
      const key = event.key.toLowerCase();
      if (["j", "k", "arrowup", "arrowdown"].includes(key)) {
        event.preventDefault();
        if (!(event.target as HTMLElement).closest(".bench-bar")) event.currentTarget.focus({ preventScroll: true });
        onStep(key === "j" || key === "arrowdown" ? 1 : -1);
      }
    }}>
    <header className="bench-bar">
      {header}
      <div className="bench-actions flex items-center gap-1">
        {actions}
        <button type="button" className="bench-close" aria-label="Close workbench" title="Close (Esc)" onClick={onClose}><X size={16} /></button>
      </div>
    </header>
    {children}
  </Panel>;
}
