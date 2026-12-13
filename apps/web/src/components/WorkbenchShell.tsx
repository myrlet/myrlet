import { type ReactNode, type RefObject } from "react";
import { X } from "lucide-react";
import { Dialog } from "../shared/ui/Dialog";
import { Tooltip } from "../shared/ui/Tooltip";

interface Props {
  label: string;
  header: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
  onClose: () => void;
  onStep?: (delta: number) => void;
  fallbackRef: RefObject<HTMLElement | null>;
}

/** A fixed frame with an inert canvas and independently scrolling panes. */
export function WorkbenchShell({ label, header, actions, children, onClose, onStep, fallbackRef }: Props) {
  return (
    <Dialog
      label={label}
      workbench
      className="bench flex flex-col overflow-clip bg-surface text-ink"
      onClose={onClose}
      returnFocus={fallbackRef}
      onKeyDown={(event) => {
        const target = event.target as HTMLElement;
        if (target.closest("dialog[open], [role=dialog]:not(.bench)")) return;
        if (
          !onStep ||
          event.defaultPrevented ||
          event.metaKey ||
          event.ctrlKey ||
          event.altKey ||
          event.nativeEvent.isComposing
        )
          return;
        if (target.closest("input,textarea,select,[contenteditable=true],[role=menu]")) return;
        const key = event.key.toLowerCase();
        if (["j", "k", "arrowup", "arrowdown"].includes(key)) {
          event.preventDefault();
          if (!target.closest(".bench-bar")) event.currentTarget.focus({ preventScroll: true });
          onStep(key === "j" || key === "arrowdown" ? 1 : -1);
        }
      }}
    >
      <header className="bench-bar">
        {header}
        <div className="bench-actions flex items-center gap-1 justify-self-end">
          {actions}
          <Tooltip label="Close (Esc)">
            <button type="button" className="bench-close" onClick={onClose} aria-label="Close workbench">
              <X size={16} />
            </button>
          </Tooltip>
        </div>
      </header>
      {children}
    </Dialog>
  );
}
