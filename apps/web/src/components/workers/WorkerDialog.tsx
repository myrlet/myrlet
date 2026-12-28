import { useWorkerPanelDismiss } from "./useWorkerPanelDismiss";
import { IconButton } from "../../shared/ui/Button";
import { useEffect, useRef, type ReactNode } from "react";
import { X } from "lucide-react";

/**
 * Inline panel inside Workers detail (replaces nested modal-over-modal).
 * Intercepts Escape so it closes this panel without dismissing the outer Workers workbench.
 */
export function WorkerDialog({ title, children, close }: { title: string; children: ReactNode; close: () => void }) {
  const panelRef = useRef<HTMLDivElement>(null);
  useWorkerPanelDismiss(panelRef, close);

  useEffect(() => {
    const panel = panelRef.current;
    const target = panel?.querySelector<HTMLElement>("input, textarea, select, button") ?? panel;
    target?.focus({ preventScroll: true });
  }, []);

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
