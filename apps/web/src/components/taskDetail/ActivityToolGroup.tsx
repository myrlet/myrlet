/** One collapsible group of adjacent reasoning blocks or repeated file reads. */

import { useEffect, useState } from "react";
import { ChevronRight } from "lucide-react";

import type { ActivityItem } from "../../api/types";
import { toggleIn } from "../../model/taskFilters";
import { ActivityRow } from "./ActivityRow";
import { activityIcon } from "./activityFacts";
import type { ActivityGroupKind } from "./activityGrouping";

export function ActivityToolGroup({
  items,
  label,
  target,
  kind,
  onCopyText,
  focusSeq,
  onOpenWide,
}: {
  readonly items: readonly ActivityItem[];
  readonly label: string;
  readonly target: string | null;
  readonly kind: ActivityGroupKind;
  readonly onCopyText: (label: string, text: string) => void;
  readonly focusSeq?: number | null;
  readonly onOpenWide?: (seq: number) => void;
}) {
  const [open, setOpen] = useState(false);
  const [expandedRows, setExpandedRows] = useState<ReadonlySet<number>>(() => new Set());
  useEffect(() => {
    if (focusSeq !== null && focusSeq !== undefined && items.some((item) => item.seq === focusSeq)) {
      setOpen(true);
      setExpandedRows((current) => toggleIn(current, focusSeq));
    }
  }, [focusSeq, items]);
  const first = items[0].seq;
  const last = items[items.length - 1].seq;
  const Icon = activityIcon(items[0]);
  const countLabel =
    kind === "reasoning" ? `${items.length} reasoning blocks` : `${items.length} reads`;

  return (
    <li className="raw-logs activity-group-item">
      <details
        className="activity-tool-group"
        data-tool={kind}
        open={open}
        onToggle={(event) => setOpen(event.currentTarget.open)}
      >
        <summary>
          <ChevronRight size={12} aria-hidden="true" className="activity-group-chevron" />
          <span className="activity-seq mono tabular">
            {first}–{last}
          </span>
          <Icon size={13} strokeWidth={1.75} aria-hidden="true" />
          <span className="activity-kind">{label}</span>
          {target === null ? null : (
            <span className="activity-group-target mono">{target}</span>
          )}
          <span className="activity-group-count">{countLabel}</span>
        </summary>
        <ul className="activity-group-list">
          {items.map((item) => (
            <ActivityRow
              key={item.seq}
              item={item}
              expanded={expandedRows.has(item.seq)}
              onToggle={(seq) => setExpandedRows((current) => toggleIn(current, seq))}
              onCopyText={onCopyText}
              onOpenWide={onOpenWide}
            />
          ))}
        </ul>
      </details>
    </li>
  );
}
