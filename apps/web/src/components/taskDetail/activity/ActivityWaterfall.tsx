import { useMemo, useState } from "react";
import { ArrowUpRight, Check, Copy } from "lucide-react";
import type { ActivityItem } from "../../../api/types";
import { formatDurationMs } from "../../../format";
import { useCopyFeedback } from "../../../shared/hooks/useCopyFeedback";
import { reportedError } from "../activityFacts";

function itemDurationMs(item: ActivityItem): number | null {
  if (item.kind === "toolCall" || item.kind === "reasoning" || item.kind === "backgroundTask") {
    return typeof item.data.durationMs === "number" ? item.data.durationMs : null;
  }
  return null;
}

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
  const spans = useMemo(() => {
    const list = items.filter((item) => item.kind !== "lifecycle");
    const times = list.map((it) => it.timestampMs ?? it.receivedAtMs).filter((t): t is number => typeof t === "number");
    const minT = times.length ? Math.min(...times) : 0;
    const maxEnd = list.reduce((acc, it, idx) => {
      const t = it.timestampMs ?? it.receivedAtMs ?? (minT + idx * 1000);
      const d = itemDurationMs(it) ?? 200;
      return Math.max(acc, t + d);
    }, minT + 1000);
    const range = Math.max(1000, maxEnd - minT);
    return list.map((item, idx) => {
      const start = item.timestampMs ?? item.receivedAtMs ?? (minT + (idx / Math.max(1, list.length)) * range);
      const dur = itemDurationMs(item);
      const leftPct = Math.max(0, Math.min(96, ((start - minT) / range) * 100));
      const widthPct = Math.max(1.5, Math.min(100 - leftPct, ((dur ?? range * 0.02) / range) * 100));
      const tone = reportedError(item) ? "error"
        : item.kind === "reasoning" ? "reasoning"
          : item.kind === "toolCall" ? "tool"
            : "message";
      return { item, leftPct, widthPct, dur, offsetMs: Math.max(0, start - minT), tone };
    });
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
          <span>Span</span>
          <span>Timeline ({spans.length})</span>
          <span>Duration</span>
        </div>
        {spans.map((span) => {
          const active = selected?.item.seq === span.item.seq;
          return (
            <button
              key={span.item.seq}
              type="button"
              role="option"
              aria-selected={active}
              className="activity-wf-row"
              data-tone={span.tone}
              onClick={() => setSelectedSeq(span.item.seq)}
            >
              <span className="activity-wf-name truncate">{itemLabel(span.item)}</span>
              <span className="activity-wf-track" aria-hidden="true">
                <i style={{ left: `${span.leftPct}%`, width: `${span.widthPct}%` }} />
              </span>
              <span className="activity-wf-dur tabular">
                {span.dur != null ? formatDurationMs(span.dur) : "—"}
              </span>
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
            <span>Offset +{formatDurationMs(selected.offsetMs) ?? "0s"}</span>
            {selected.dur != null && <span>Took {formatDurationMs(selected.dur)}</span>}
            {selected.item.roundNumber != null && <span>Round {selected.item.roundNumber}</span>}
          </div>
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
