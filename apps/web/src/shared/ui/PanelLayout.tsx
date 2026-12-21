import "./panel-layout.css";
import type { ComponentPropsWithRef, ReactNode } from "react";
import { X } from "lucide-react";
import { DialogClose } from "./Dialog";
import { Tooltip } from "./Tooltip";

/** Dialogs delegate dismissal to Base UI. Non-modal drawers close directly. */
export function PanelHeader({ children, actions, onClose }: {
  children: ReactNode;
  actions?: ReactNode;
  onClose?: () => void;
}) {
  return (
    <header className="bench-bar">
      {children}
      <div className="bench-actions flex items-center gap-1 justify-self-end">
        {actions}
        {onClose ? (
          <button type="button" className="bench-close" aria-label="Close workbench" title="Close (Esc)" onClick={onClose}><X size={16} /></button>
        ) : (
          <Tooltip label="Close (Esc)">
            <DialogClose className="bench-close" aria-label="Close workbench"><X size={16} /></DialogClose>
          </Tooltip>
        )}
      </div>
    </header>
  );
}

/** Keep both panes mounted while reading so focus targets and scroll positions survive Back. */
export function MasterDetail({ layout = "split", reading, ...props }: Omit<ComponentPropsWithRef<"div">, "className"> & {
  layout?: "split" | "inventory" | "stack";
  reading?: boolean;
}) {
  return <div className="master-detail" data-layout={layout} data-reading={reading || undefined} {...props} />;
}
