import { Tooltip as Base } from "@base-ui/react/tooltip";
import type { ReactElement, ReactNode } from "react";

export function Tooltip({ label, children }: { label: ReactNode; children: ReactElement }) {
  return (
    <Base.Root disableHoverablePopup>
      <Base.Trigger render={children} delay={150} />
      <Base.Portal>
        <Base.Positioner sideOffset={6} collisionPadding={8} className="z-popover pointer-events-none">
          <Base.Popup
            role="tooltip"
            className="ui-tooltip rounded-control border border-line bg-raised px-2 py-1 text-xs text-ink shadow-lg"
          >
            {label}
          </Base.Popup>
        </Base.Positioner>
      </Base.Portal>
    </Base.Root>
  );
}
