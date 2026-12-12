/**
 * Shared quiet action: a small icon plus a text label, used for Copy,
 * Show more/less, and Open full in Result & Artifacts and Task instructions.
 * One visual treatment keeps secondary reading actions calm and consistent.
 */

import type { LucideIcon } from "lucide-react";
import type { ReactNode } from "react";

export function QuietLink({
  icon: Icon,
  children,
  onClick,
  title,
  expanded,
  disabled = false,
  reportTrigger = false,
}: {
  readonly icon: LucideIcon;
  readonly children: ReactNode;
  readonly onClick: () => void;
  readonly title?: string;
  readonly expanded?: boolean;
  readonly disabled?: boolean;
  /** Marks the Result/summary reader trigger for focus restoration. */
  readonly reportTrigger?: boolean;
}) {
  return (
    <button
      type="button"
      className="quiet-link"
      onClick={onClick}
      title={title}
      aria-expanded={expanded}
      disabled={disabled}
      data-report-trigger={reportTrigger ? "true" : undefined}
    >
      <Icon size={12} strokeWidth={1.75} aria-hidden="true" />
      <span>{children}</span>
    </button>
  );
}
