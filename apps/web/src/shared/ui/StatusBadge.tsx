import type { ReactNode } from "react";

export function StatusBadge({ label, tone, title, children, variant, compact, ...attributes }: {
  label: string;
  tone: string;
  title: string;
  children: ReactNode;
  variant?: "icon" | "labeled";
  compact?: boolean;
}) {
  const icon = variant === "icon";
  return (
    <span {...attributes} className="status-badge" data-tone={tone} data-variant={variant}
      data-compact={!icon && compact || undefined} role={icon ? "img" : undefined}
      aria-label={icon ? label : undefined} title={title}>
      {children}
      {!icon && <span className="status-label">{label}</span>}
    </span>
  );
}
