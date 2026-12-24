import { ChevronRight, File, Terminal } from "lucide-react";
import type { ActivityItem } from "../../../api/types";
import { formatDurationMs } from "../../../format";
import { activityDurationMs } from "../../../model/activityTiming";
import { batchPreview, reasoningGroupMeta } from "../activityFacts";
import { ActivityDuration, ActivityIcon, ActivityStamp } from "./rowParts";

function completeDuration(items: readonly ActivityItem[]): number | null {
  const durations = items.map(activityDurationMs);
  return durations.every((value): value is number => value != null)
    ? durations.reduce((sum, value) => sum + value, 0)
    : null;
}

export function ToolGroupSummary({ items, name, durationReferenceMs }: {
  items: ActivityItem[];
  name: "read" | "shell";
  durationReferenceMs?: number;
}) {
  const first = items[0];
  const summary = batchPreview(items, name);
  const durationMs = completeDuration(items);
  return <summary className="log-line tool-batch">
    <ActivityStamp timestampMs={first.timestampMs} receivedAtMs={first.receivedAtMs} seq={first.seq} round={first.roundNumber} />
    <ActivityIcon kind="toolCall" label={name === "read" ? "Read" : "Shell"} glyph={name === "read" ? File : Terminal} />
    <span className="log-summary">
      <span className="batch-count">{name === "read" ? `Read ${items.length} files` : `Ran ${items.length} commands`}</span>
      {summary && <span className="batch-preview" title={summary}>{summary}</span>}
    </span>
    <ActivityDuration ms={durationMs} referenceMs={durationReferenceMs} />
    <ChevronRight size={13} className="log-chevron" aria-hidden />
  </summary>;
}

function reasoningGroupSummary(items: readonly ActivityItem[]): string {
  const duration = completeDuration(items);
  const durationText = formatDurationMs(duration);
  const meta = reasoningGroupMeta(items).filter(part => part !== durationText);
  const summary = `${items.length} reasoning steps · no summary supplied`;
  return meta.length > 0 ? `${summary} · ${meta.join(" · ")}` : summary;
}

export function ReasoningGroupSummary({ items, durationReferenceMs }: {
  items: readonly ActivityItem[];
  durationReferenceMs?: number;
}) {
  const durationMs = completeDuration(items);
  return <summary className="log-line">
    <ActivityStamp
      timestampMs={items[0].timestampMs}
      receivedAtMs={items[0].receivedAtMs}
      seq={items[0].seq}
      round={items[0].roundNumber}
    />
    <ActivityIcon kind="reasoning" label="Reasoning" />
    <span className="log-summary">{reasoningGroupSummary(items)}</span>
    <ActivityDuration ms={durationMs} referenceMs={durationReferenceMs} />
    <ChevronRight size={13} className="log-chevron" aria-hidden />
  </summary>;
}

// A native turn is not a Myrlet Round. Fold only plain, adjacent markers
// from one known source. Keep stops, retries, gaps and uncertain origins visible.
export function plainTurn(item: ActivityItem, phase: "start" | "end") {
  return item.kind === "lifecycle" && item.data.scope === "turn" && item.data.phase === phase &&
    item.data.stopReason == null && !item.data.aborted && !item.data.willRetry;
}
