import { Menu } from "@base-ui/react/menu";
import type { ComponentProps, ReactElement, ReactNode } from "react";

export function DropdownMenu({
  label,
  trigger,
  children,
  className,
  align = "end",
  matchWidth,
  onOpenChange,
  onOpenChangeComplete,
  finalFocus,
}: {
  label: string;
  trigger: ReactElement;
  children: ReactNode;
  className?: string;
  align?: "start" | "end";
  matchWidth?: boolean;
  onOpenChange?: (open: boolean) => void;
  onOpenChangeComplete?: (open: boolean) => void;
  finalFocus?: ComponentProps<typeof Menu.Popup>["finalFocus"];
}) {
  return (
    <Menu.Root modal={false} onOpenChange={onOpenChange} onOpenChangeComplete={onOpenChangeComplete}>
      <Menu.Trigger render={trigger} />
      <Menu.Portal>
        <Menu.Positioner align={align} sideOffset={6} collisionPadding={8} className="z-popover">
          <Menu.Popup
            aria-label={label}
            finalFocus={finalFocus}
            className={`ui-popup flex max-h-[min(var(--menu-max-height,100vh),var(--available-height))] max-w-[calc(100vw-16px)] flex-col overflow-auto rounded-control border border-line bg-raised p-1 text-ink shadow-xl ${matchWidth ? "w-[var(--anchor-width)]" : ""} ${className ?? ""}`}
          >
            {children}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}
export const MenuItem = Menu.Item;
export const MenuCheckbox = Menu.CheckboxItem;
export const MenuRadioGroup = Menu.RadioGroup;
export const MenuRadio = Menu.RadioItem;
