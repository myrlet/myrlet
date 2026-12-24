import { ArrowDownWideNarrow } from "lucide-react";
import { useMemo, useRef, useState, type CSSProperties } from "react";
import type { ActivityItem } from "../../api/types";
import { formatDurationMs } from "../../format";
import { activityDurationMs } from "../../model/activityTiming";
import { DropdownMenu, MenuItem } from "../../shared/ui/DropdownMenu";
import { activityPreview } from "./activityFacts";

/** Rank only loaded calls. The underlying timeline always stays in sequence order. */
export function ToolDurations({ items, onLocate }: {
  items: readonly ActivityItem[];
  onLocate: (seq: number) => void;
}) {
  const [open, setOpen] = useState(false);
  const jumping = useRef(false);
  const calls = useMemo(() => open ? items.flatMap(item => {
    const ms = activityDurationMs(item);
    return item.kind === "toolCall" && ms != null ? [{ item, ms }] : [];
  }).sort((a, b) => b.ms - a.ms || a.item.seq - b.item.seq) : [], [items, open]);
  if (!items.some(item => item.kind === "toolCall" && activityDurationMs(item) != null)) return null;
  const label = "Tool calls by duration";
  const maxMs = calls[0]?.ms ?? 0;
  return (
    <DropdownMenu label={label} className="tool-durations" finalFocus={() => !jumping.current}
      onOpenChange={next => { if (next) jumping.current = false; setOpen(next); }}
      trigger={<button type="button" className="activity-util-btn" aria-label={label} title={label}>
        <ArrowDownWideNarrow size={15} aria-hidden />
      </button>}>
      <span className="tool-duration-caption">Loaded calls · longest first</span>
      {calls.map(({ item, ms }) => {
        const name = item.data.name;
        const error = item.data.isError === true;
        const preview = activityPreview(item);
        const time = formatDurationMs(ms);
        const share = maxMs > 0 ? Math.max(4, Math.round((ms / maxMs) * 100)) : 0;
        const description = `Jump to ${name} #${item.seq} · ${time}${error ? " · error" : ""}${preview ? ` · ${preview}` : ""}`;
        return <MenuItem key={item.seq} title={description} aria-label={description} data-tool={item.seq}
          className="activity-overflow-item tool-duration-item" data-error={error || undefined}
          style={{ "--tool-share": `${share}%` } as CSSProperties}
          onClick={() => { jumping.current = true; onLocate(item.seq); }}>
          <span className="mono">#{item.seq}</span>
          <span className="truncate">{name}{error && " · error"}{preview && ` · ${preview}`}</span>
          <span className="tabular">{time}</span>
        </MenuItem>;
      })}
    </DropdownMenu>
  );
}
