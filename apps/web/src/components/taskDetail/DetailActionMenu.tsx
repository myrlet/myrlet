import { MoreHorizontal } from "lucide-react";

import type { ReactNode, RefObject } from "react";
import { DropdownMenu } from "../../shared/ui/DropdownMenu";

export function DetailActionMenu({
  label,
  triggerRef,
  children,
}: {
  readonly label: string;
  readonly triggerRef?: RefObject<HTMLButtonElement | null>;
  readonly children: ReactNode;
}) {
  return (
    <DropdownMenu
      label={label}
      className="activity-overflow-menu"
      trigger={
        <button
          ref={triggerRef}
          type="button"
          aria-label={label}
          title={label}
          className="activity-util-btn activity-util-icon"
        >
          <MoreHorizontal size={14} aria-hidden="true" />
        </button>
      }
    >
      {children}
    </DropdownMenu>
  );
}
