import { IconButton } from "../../shared/ui/Button";
import type { ReactNode } from "react";
import { X } from "lucide-react";
import { Dialog } from "../../shared/ui/Dialog";

export function WorkerDialog({ title, children, close }: { title: string; children: ReactNode; close: () => void }) {
  return (
    <Dialog className="worker-pair-dialog worker-tool" label={title} onClose={close}>
      <header>
        <strong>{title}</strong>
        <IconButton label={`Close ${title}`} onClick={close}>
          <X size={16} />
        </IconButton>
      </header>
      {children}
    </Dialog>
  );
}
