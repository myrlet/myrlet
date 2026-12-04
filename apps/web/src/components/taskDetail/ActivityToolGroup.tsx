/** One collapsible group of repeated read/edit/write tool calls. */

import { useEffect, useState } from "react";
import { ChevronRight } from "lucide-react";

import type { ActivityItem } from "../../api/types";
import { toggleIn } from "../../model/taskFilters";
import { ActivityRow } from "./ActivityRow";
import { toolIcon, toolPresentation } from "./activityFacts";
import { basename } from "./activityGrouping";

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
  readonly kind: "read" | "edit" | "write";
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
  const Icon = toolIcon();
  const fileNames = Array.from(
    new Set(
      items
        .map((item) => toolPresentation(item).target)
        .filter((path): path is string => path !== null)
        .map((path) => basename(path)),
    ),
  );
  const groupTarget =
    kind === "read"
      ? `${fileNames.slice(0, 2).join(", ")}${
          fileNames.length > 2 ? ` +${fileNames.length - 2}` : ""
        }`
      : fileNames[0] ?? basename(target);
  return (
    <li className="raw-logs activity-group-item">
      <details
        className="activity-tool-group"
        data-tool={kind}
        open={open}
        onToggle={(event) => setOpen(event.currentTarget.open)}
      >
        <summary>
          <ChevronRight
            size={12}
            aria-hidden="true"
            className="activity-group-chevron"
          />
          <span className="activity-seq mono tabular">
            {first}–{last}
          </span>
          <Icon size={13} strokeWidth={1.75} aria-hidden="true" />
          <span className="activity-kind">{label}</span>
          <span className="activity-group-target mono">{groupTarget}</span>
          <span className="activity-group-count">
            {items.length} 次{kind === "read" ? "读取" : "修改"}
          </span>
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
