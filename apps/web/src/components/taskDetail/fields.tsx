/**
 * Small factual value cells used by the Overview metadata grid.
 *
 * Each one states a Hub fact or an explicit empty value; none of them guesses,
 * rounds, or derives a verdict.
 */

import type { ReactNode } from "react";

import { formatRelativeTime } from "../../format";

/** Concise relative age; the full ISO timestamp stays in the tooltip. */
export function TimestampValue({ ms }: { ms: number | null }) {
  if (ms == null) {
    return <span className="detail-value cell-empty">—</span>;
  }
  const date = new Date(ms);
  const iso = Number.isNaN(date.getTime()) ? String(ms) : date.toISOString();
  return (
    <span className="detail-value mono detail-updated-time" title={iso}>
      {formatRelativeTime(ms)}
    </span>
  );
}

/** Monospace identifier cell with an explicit empty state. */
export function IdValue({ id, empty = "—" }: { id: string | null; empty?: string }) {
  if (id == null || id === "") {
    return <span className="detail-value cell-empty">{empty}</span>;
  }
  return <span className="detail-value mono">{id}</span>;
}

export function MetaCell({
  label,
  icon,
  children,
}: {
  label: string;
  /** A decorative 12px glyph beside the label; the label still carries the meaning. */
  icon?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="meta-cell">
      <span className="meta-label">
        {icon}
        {label}
      </span>
      <span className="meta-value">{children}</span>
    </div>
  );
}
