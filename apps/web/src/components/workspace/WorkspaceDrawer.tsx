import { useEffect, useRef, type ReactNode, type RefObject } from "react";
import { X } from "lucide-react";
import { isPlainKey } from "../../shared/ui/isPlainKey";

/** Non-modal reader. The canvas and the workspace navigation stay interactive. */
export function WorkspaceDrawer({ label, header, actions, children, onClose, fallbackRef, onStep, className = "" }: {
  label: string;
  header: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
  onClose: () => void;
  fallbackRef?: RefObject<HTMLElement | null>;
  onStep?: (delta: number) => void;
  className?: string;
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
        (target?.offsetWidth ? target : document.querySelector<HTMLElement>(".workspace-settings-trigger"))?.focus({ preventScroll: true });
      }
    };
  }, []);
  return <aside ref={panel} role="dialog" tabIndex={-1} aria-label={label} className={`bench workspace-drawer ${className}`}
    onKeyDown={event => {
      if (!onStep || !isPlainKey(event) || (event.target as HTMLElement).closest('input,textarea,[contenteditable=true],[role=menu]')) return;
      const key = event.key.toLowerCase();
      if (["j", "k", "arrowup", "arrowdown"].includes(key)) {
        event.preventDefault();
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
  </aside>;
}
