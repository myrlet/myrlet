import { Popover as Base } from "@base-ui/react/popover";
import type { ReactElement, ReactNode, RefObject } from "react";

export const PopoverClose = Base.Close;
export type PopoverActions = Base.Root.Actions;

export function Popover({
  label,
  trigger,
  children,
  className,
  actionsRef,
  align = "end",
}: {
  label: string;
  trigger: ReactElement;
  children: ReactNode;
  className?: string;
  actionsRef?: RefObject<PopoverActions | null>;
  align?: "start" | "center" | "end";
}) {
  return (
    <Base.Root actionsRef={actionsRef}>
      <Base.Trigger render={trigger} />
      <Base.Portal>
        <Base.Positioner align={align} sideOffset={6} collisionPadding={8} className="z-popover">
          <Base.Popup
            aria-label={label}
            className={`ui-popup max-h-[var(--available-height)] max-w-[calc(100vw-16px)] overflow-auto rounded-control border border-line bg-raised p-3 text-ink ${className ?? ""}`}
          >
            {children}
          </Base.Popup>
        </Base.Positioner>
      </Base.Portal>
    </Base.Root>
  );
}
