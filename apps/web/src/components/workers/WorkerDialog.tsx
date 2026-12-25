import { IconButton } from "../../shared/ui/Button";
import { useEffect, useRef, type ReactNode } from "react";
import { X } from "lucide-react";

/**
 * Inline panel inside Workers detail (replaces nested modal-over-modal).
 * Intercepts Escape so it closes this panel without dismissing the outer Workers workbench.
 */
export function WorkerDialog({ title, children, close }: { title: string; children: ReactNode; close: () => void }) {
  const panelRef = useRef<HTMLDivElement>(null);
  const openerRef = useRef<HTMLElement | null>(
    typeof document !== "undefined" && document.activeElement instanceof HTMLElement ? document.activeElement : null,
  );

  useEffect(() => {
    const opener = openerRef.current;
    const target = panelRef.current?.querySelector<HTMLElement>("input, textarea, select, button") ?? panelRef.current;
    target?.focus({ preventScroll: true });

    const onKeyDown = (event: KeyboardEvent): void => {
      if (event.key !== "Escape" || event.defaultPrevented || event.isComposing) return;
      event.preventDefault();
      event.stopPropagation();
      close();
    };
    document.addEventListener("keydown", onKeyDown, true);
    return () => {
      document.removeEventListener("keydown", onKeyDown, true);
      if (opener?.isConnected) {
        queueMicrotask(() => {
          if (opener.isConnected) opener.focus({ preventScroll: true });
        });
      }
    };
  }, [close]);

  return (
    <div
      ref={panelRef}
      role="group"
      aria-label={title}
      tabIndex={-1}
      className="worker-inline-panel worker-tool"
    >
      <header>
        <strong>{title}</strong>
        <IconButton label={`Close ${title}`} onClick={close}>
          <X size={16} />
        </IconButton>
      </header>
      {children}
    </div>
  );
}
