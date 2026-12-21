import type { ReactNode } from "react";
import { X } from "lucide-react";
import { Dialog } from "../../shared/ui/Dialog";

export function TaskSheet({
  title,
  close,
  children,
  actions,
}: {
  title: string;
  close: () => void;
  children: ReactNode;
  actions?: ReactNode;
}) {
  return (
    <Dialog
      label={title}
      className="task-sheet flex w-[min(90vw,760px)] max-h-[78vh] flex-col overflow-clip rounded-card border border-line shadow-xl"
      onClose={close}
    >
      <header className="flex shrink-0 items-center gap-2 border-b border-line px-4 py-3 sm:px-6 text-sm">
        <strong className="mr-auto truncate">{title}</strong>
        {actions}
        <button type="button" className="icon-button" aria-label={`Close ${title}`} onClick={close}>
          <X size={16} />
        </button>
      </header>
      <div className="min-h-0 overflow-auto overscroll-contain px-4 py-4 sm:px-6 sm:py-5">{children}</div>
    </Dialog>
  );
}
