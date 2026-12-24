import { isPlainKey } from "../shared/ui/isPlainKey";
import { type ReactNode, type RefObject } from "react";
import { PanelHeader } from "../shared/ui/PanelLayout";
import { Dialog } from "../shared/ui/Dialog";

interface Props {
  label: string;
  className?: string;
  header: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
  onClose: () => void;
  onStep?: (delta: number) => void;
  fallbackRef: RefObject<HTMLElement | null>;
}

/** A fixed frame with an inert canvas and independently scrolling panes. */
export function WorkbenchShell({ label, className = "", header, actions, children, onClose, onStep, fallbackRef }: Props) {
  return (
    <Dialog
      label={label}
      workbench
      className={`bench overflow-clip ${className}`}
      onClose={onClose}
      returnFocus={fallbackRef}
      resolveFinalFocus={() => document.querySelector<HTMLButtonElement>(".history-ledger-row[data-reading]")}
      onKeyDown={(event) => {
        const target = event.target as HTMLElement;
        if (target.closest("dialog[open], [role=dialog]:not(.bench)")) return;
        if (!onStep || !isPlainKey(event)) return;
        if (target.closest("input,textarea,select,[contenteditable=true],[role=menu]")) return;
        const key = event.key.toLowerCase();
        if (["j", "k", "arrowup", "arrowdown"].includes(key)) {
          event.preventDefault();
          if (!target.closest(".bench-bar")) event.currentTarget.focus({ preventScroll: true });
          onStep(key === "j" || key === "arrowdown" ? 1 : -1);
        }
      }}
    >
      <PanelHeader actions={actions}>{header}</PanelHeader>
      {children}
    </Dialog>
  );
}
