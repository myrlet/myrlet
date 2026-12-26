import { useMemo, useState } from "react";
import { ArrowUpRight, Check, Copy } from "lucide-react";
import type { ActivityItem } from "../../../api/types";
import { formatDurationMs, formatTimestamp } from "../../../format";
import { activityDurationMs } from "../../../model/activityTiming";
import { isPlainKey } from "../../../shared/ui/isPlainKey";
import { useCopyFeedback } from "../../../shared/hooks/useCopyFeedback";
import { activityDisplayTime, activityTimeSourceLabel, reportedError } from "../activityFacts";
import { ActivityStamp } from "./rowParts";

function itemLabel(item: ActivityItem): string {
  switch (item.kind) {
    case "toolCall":
      return item.data.name || "Tool";
    case "reasoning":
      return "Reasoning";
    case "message":
      return item.data.role === "user" ? "User prompt" : "Assistant";
    case "error":
      return "Harness error";
    case "backgroundTask":
      return item.data.description || "Background task";
    case "output":
      return "Output";
    case "notification":
      return "Notification";
    default:
      return item.kind;
  }
}

function itemPayloadText(item: ActivityItem): { input?: string; output?: string } {
  if (item.kind === "toolCall") {
    const input = item.data.input == null ? undefined
      : typeof item.data.input === "string" ? item.data.input : JSON.stringify(item.data.input, null, 2);
    const output = item.data.output == null ? undefined
      : typeof item.data.output === "string" ? item.data.output : JSON.stringify(item.data.output, null, 2);
    return { input, output };
  }
  if (item.kind === "message" || item.kind === "output") return { output: item.data.text };
  if (item.kind === "error") {
    const output = item.data.code ? `[${item.data.code}] ${item.data.text}` : item.data.text;
    return { output };
  }
  if (item.kind === "reasoning") return { output: item.data.text || item.data.displaySummary || "No summary supplied" };
  return {};
}

export function ActivityWaterfall({
  items,
  onLocateInStream,
}: {
  readonly items: readonly ActivityItem[];
  readonly onLocateInStream: (seq: number) => void;
}) {
  const { spans, origin, scale } = useMemo(() => {
    // Retain seq order even if source clocks disagree. Receipt time is not a native event time.
    let origin = Infinity;
    let right = -Infinity;
    const spans = items.filter(item => item.kind !== "lifecycle").map(item => {
      const time = activityDisplayTime(item);
      const dur = activityDurationMs(item);
      const native = time?.source === "source" ? time.ms : null;
      if (native !== null) {
        origin = Math.min(origin, native);
        right = Math.max(right, native + (dur ?? 0));
      }
      return { item, time, native, dur };
    });
    return { spans, origin, scale: Math.max(1, right - origin) };
  }, [items]);

  const [selectedSeq, setSelectedSeq] = useState<number | null>(() => spans[0]?.item.seq ?? null);
  const selected = spans.find((s) => s.item.seq === selectedSeq) ?? spans[0] ?? null;
  const payload = selected ? itemPayloadText(selected.item) : null;
  const inputCopy = useCopyFeedback();
  const outputCopy = useCopyFeedback();

  if (spans.length === 0) {
    return <p className="activity-empty text-muted" role="status">No spans to inspect in this filter.</p>;
  }

  return (
    <div className="activity-waterfall" aria-label="Activity waterfall">
      <div className="activity-wf-list" role="listbox" aria-label="Execution spans">
        <div className="activity-wf-axis tabular">
          <span>Event · time source</span>
          <span>Native time</span>
          <span>Duration</span>
        </div>
        {spans.map(({ item, native, dur }, index) => {
          const left = native === null ? null : `${100 * (native - origin) / scale}%`;
          const tone = reportedError(item) ? "error" : item.kind === "toolCall" ? "tool" : item.kind;
          return (
            <button
              key={item.seq}
              type="button"
              role="option"
              aria-selected={selected?.item.seq === item.seq}
              className="activity-wf-row"
              data-tone={tone}
              tabIndex={selected?.item.seq === item.seq ? 0 : -1}
              onKeyDown={event => {
                if (!isPlainKey(event)) return;
                let next: number;
                switch (event.key) {
                  case "ArrowUp": next = Math.max(0, index - 1); break;
                  case "ArrowDown": next = Math.min(spans.length - 1, index + 1); break;
                  case "Home": next = 0; break;
                  case "End": next = spans.length - 1; break;
                  default: return;
                }
                event.preventDefault();
                setSelectedSeq(spans[next].item.seq);
                event.currentTarget.parentElement?.querySelectorAll<HTMLElement>('[role="option"]')[next]?.focus();
              }}
              onClick={() => setSelectedSeq(item.seq)}
            >
              <span className="activity-wf-name truncate">
                {itemLabel(item)}
                <ActivityStamp timestampMs={item.timestampMs} receivedAtMs={item.receivedAtMs} seq={item.seq} />
              </span>
              <span className="activity-wf-track" aria-hidden="true">
                {left !== null && (dur !== null && dur > 0
                  ? <i style={{ left, width: `${100 * dur / scale}%` }} />
                  : <span className="activity-wf-point" style={{ left }} />)}
              </span>
              <span className="activity-wf-dur tabular">{formatDurationMs(dur) ?? "Unknown"}</span>
            </button>
          );
        })}
      </div>
      {selected && (
        <aside className="activity-wf-inspector" aria-label="Span inspector">
          <div className="activity-wf-inspector-head">
            <div>
              <strong>{itemLabel(selected.item)}</strong>
              <span className="mono muted"> #{selected.item.seq}</span>
            </div>
            <button
              type="button"
              className="bench-copy"
              onClick={() => onLocateInStream(selected.item.seq)}
            >
              In stream <ArrowUpRight size={12} aria-hidden />
            </button>
          </div>
          <div className="activity-wf-inspector-meta tabular">
            <span>{selected.time
              ? `${activityTimeSourceLabel(selected.time.source)} · ${formatTimestamp(selected.time.ms)}`
              : "Sequence only · time unknown"}</span>
            <span>{selected.dur === null ? "Duration unknown" : `Took ${formatDurationMs(selected.dur)}`}</span>
            {selected.item.roundNumber != null && <span>Round {selected.item.roundNumber}</span>}
          </div>
          <span className="activity-wf-key">Position uses native event time only. Dots mark events; bar length shows reported duration.</span>
          {payload?.input && (
            <div className="activity-wf-block">
              <div className="activity-wf-label flex items-center justify-between gap-2">
                <span>Input{payload.input.length > 1200 ? ` · showing first 1,200 of ${payload.input.length.toLocaleString()} chars` : ""}</span>
                <button
                  type="button"
                  className="bench-copy"
                  onClick={() => {
                    void navigator.clipboard?.writeText(payload.input!).catch(() => undefined);
                    inputCopy.flash();
                  }}
                >
                  {inputCopy.copied ? <Check size={11} aria-hidden /> : <Copy size={11} aria-hidden />}
                  {inputCopy.copied ? "Copied" : "Copy"}
                </button>
              </div>
              <pre>{payload.input.slice(0, 1200)}</pre>
            </div>
          )}
          {payload?.output && (
            <div className="activity-wf-block">
              <div className="activity-wf-label flex items-center justify-between gap-2">
                <span>Output{payload.output.length > 1600 ? ` · showing first 1,600 of ${payload.output.length.toLocaleString()} chars` : ""}</span>
                <button
                  type="button"
                  className="bench-copy"
                  onClick={() => {
                    void navigator.clipboard?.writeText(payload.output!).catch(() => undefined);
                    outputCopy.flash();
                  }}
                >
                  {outputCopy.copied ? <Check size={11} aria-hidden /> : <Copy size={11} aria-hidden />}
                  {outputCopy.copied ? "Copied" : "Copy"}
                </button>
              </div>
              <pre>{payload.output.slice(0, 1600)}</pre>
            </div>
          )}
        </aside>
      )}
    </div>
  );
}
