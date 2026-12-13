import type { ActivityItem } from "../../api/types";
import { reportedError } from "./activityFacts";

export function ActivitySpark({ items, onJump }: { items: readonly ActivityItem[]; onJump: (seq: number) => void }) {
  const timed = items.filter((item) => item.timestampMs != null);
  if (!items.length) return null;
  const byTime = timed.length === items.length;
  const min = timed.reduce((n, item) => Math.min(n, item.timestampMs!), Infinity);
  const max = timed.reduce((n, item) => Math.max(n, item.timestampMs!), -Infinity);
  return (
    <div
      className="activity-spark"
      role="group"
      aria-label={byTime ? "Activity timeline" : "Activity by event sequence"}
      title={byTime ? "Event time" : "Event order · timestamps unavailable"}
    >
      {items.map((item, i) => {
        const tool = ["toolCall", "command", "fileRead", "fileChange", "backgroundTask"].includes(item.kind);
        const fraction =
          byTime && max > min ? (item.timestampMs! - min) / (max - min) : i / Math.max(1, items.length - 1);
        const label = `#${item.seq} ${item.kind}${item.timestampMs == null ? "" : ` · ${new Date(item.timestampMs).toLocaleTimeString()}`}`;
        return (
          <button
            key={item.seq}
            title={label}
            aria-label={`Jump to ${label}`}
            type="button"
            data-tone={reportedError(item) ? "error" : tool ? "tool" : "event"}
            style={{ left: `calc(${fraction * 100}% + ${4 - fraction * 8}px)` }}
            onClick={() => onJump(item.seq)}
          />
        );
      })}
    </div>
  );
}
