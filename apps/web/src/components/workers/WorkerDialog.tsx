import { useWorkerPanelDismiss } from "./useWorkerPanelDismiss";
import { IconButton } from "../../shared/ui/Button";
import { useLayoutEffect, useRef, type ReactNode } from "react";
import { X } from "lucide-react";

/**
 * Inline panel inside Workers detail (replaces nested modal-over-modal).
 * Intercepts Escape so it closes this panel without dismissing the outer Workers workbench.
 */
export function WorkerDialog({ title, children, close }: { title: string; children: ReactNode; close: () => void }) {
  const panelRef = useRef<HTMLDivElement>(null);
  useWorkerPanelDismiss(panelRef, close);

  useLayoutEffect(() => {
    const panel = panelRef.current;
    if (!panel) return;
    const target = panel.querySelector("input") ?? panel.querySelector("button") ?? panel;
    target.focus({ preventScroll: true });
    panel.scrollIntoView?.({ block: "nearest" });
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
