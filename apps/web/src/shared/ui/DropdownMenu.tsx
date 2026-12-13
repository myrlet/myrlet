import { Menu } from "@base-ui/react/menu";
import type { ReactElement, ReactNode } from "react";

export function DropdownMenu({
  label,
  trigger,
  children,
  className,
  align = "end",
  matchWidth,
}: {
  label: string;
  trigger: ReactElement;
  children: ReactNode;
  className?: string;
  align?: "start" | "end";
  matchWidth?: boolean;
}) {
  return (
    <Menu.Root modal={false}>
      <Menu.Trigger render={trigger} />
      <Menu.Portal>
        <Menu.Positioner align={align} sideOffset={6} collisionPadding={8} className="z-popover">
          <Menu.Popup
            aria-label={label}
            className={`ui-popup flex max-h-[var(--available-height)] max-w-[calc(100vw-16px)] flex-col overflow-auto rounded-control border border-line bg-raised p-1 text-ink shadow-xl ${matchWidth ? "w-[var(--anchor-width)]" : ""} ${className ?? ""}`}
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
