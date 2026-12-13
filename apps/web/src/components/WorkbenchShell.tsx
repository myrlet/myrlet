import { type ReactNode, type RefObject } from "react";
import { X } from "lucide-react";
import { Dialog } from "../shared/ui/Dialog";
import { Kbd } from "./Kbd";

interface Props {
  label: string;
  header: ReactNode;
  children: ReactNode;
  onClose: () => void;
  onStep?: (delta: number) => void;
  fallbackRef: RefObject<HTMLElement | null>;
}

/** A fixed frame with an inert canvas and independently scrolling panes. */
export function WorkbenchShell({ label, header, children, onClose, onStep, fallbackRef }: Props) {
  return (
    <Dialog
      label={label}
      fullscreen
      className="bench flex flex-col overflow-hidden bg-surface text-ink"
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
        <button type="button" className="bench-close" onClick={onClose} aria-label="Close workbench">
          <X size={16} />
          <Kbd>Esc</Kbd>
        </button>
      </header>
      {children}
    </Dialog>
  );
}
