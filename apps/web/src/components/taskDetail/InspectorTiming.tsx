import { ChevronRight, Timer } from "lucide-react";
import { useMemo, useState } from "react";
import type { ActivityItem, RoundSummary, TaskRecord } from "../../api/types";
import { activityPreview } from "./activityFacts";
import { activityTiming } from "../../model/activityTiming";
import { formatDurationMs } from "../../format";
import { isPlainKey } from "../../shared/ui/isPlainKey";
import { useTaskClock } from "../../state/TaskClockContext";

const slowestCount = 5;

function time(ms: number | null) {
  return ms == null ? "—" : formatDurationMs(ms) ?? "—";
}

export function InspectorTiming({ task, rounds, items, onLocate, located }: {
  task: TaskRecord; rounds: readonly RoundSummary[]; items: readonly ActivityItem[];
  onLocate: (seq: number) => void; located: number | null;
}) {
  const nowMs = useTaskClock();
  const { spans, calls } = useMemo(() => activityTiming(task, rounds, items, nowMs), [task, rounds, items, nowMs]);
  const [mode, setMode] = useState<"closed" | "slowest" | "all">("closed");
  const expanded = mode !== "closed";
  const ranked = useMemo(() => [...calls].sort((a, b) => b.ms - a.ms || a.seq - b.seq), [calls]);
  const visible = useMemo(() => mode === "all" ? ranked : ranked.slice(0, slowestCount), [mode, ranked]);
  const previews = useMemo(() => {
    if (!expanded) return null;
    const shown = new Set(visible.map(call => call.seq));
    return new Map(items.filter(item => shown.has(item.seq)).map(item => [item.seq, activityPreview(item)]));
  }, [expanded, visible, items]);
  const tabStop = visible.find(c => c.seq === located)?.seq ?? visible[0]?.seq;
  const untimed = !calls.length && items.some(item => item.kind === "toolCall");
  if (!untimed && !spans.some(s => s.ms != null)) return null;
  return <div className="inspector-timing">
    <button type="button" className="timing-toggle" aria-expanded={expanded} onClick={() => setMode(expanded ? "closed" : "slowest")}>
      <Timer size={14} aria-hidden /> Timing
      <span className="timing-summary">
        {calls.length > 0 ? `${calls.length} timed ${calls.length === 1 ? "call" : "calls"} · ${time(ranked[0].ms)} max`
          : untimed ? "Tool durations not reported" : "Reported totals"}
      </span>
      <ChevronRight size={14} aria-hidden />
    </button>
    {expanded && <div className="timing-details">
      <div className="inspector-time">
        {spans.map(span => <span key={span.key} title={span.detail} data-span={span.key}>
          {span.label} <strong>{time(span.ms)}</strong>
        </span>)}
        <small>Loaded records · times may overlap</small>
      </div>
      {calls.length > slowestCount && <div className="timing-range">
        <span>{mode === "all" ? "All timed calls" : `Slowest ${slowestCount} calls`}</span>
        <button type="button" aria-expanded={mode === "all"} onClick={() => setMode(mode === "all" ? "slowest" : "all")}>
          {mode === "all" ? `Show slowest ${slowestCount}` : `Show all ${calls.length}`}
        </button>
      </div>}
      {calls.length > 0 && (
        <div className="timing-calls" role="group" aria-label="Tool durations, longest first">
          {visible.map(({ seq, name, ms, error }) => {
            const preview = previews?.get(seq);
            const label = `Jump to ${name} #${seq} · ${time(ms)}${error ? " · error" : ""}${preview ? ` · ${preview}` : ""}`;
            return <button type="button" key={seq} title={label} aria-label={label} data-tool={seq}
              tabIndex={seq === tabStop ? 0 : -1}
              data-error={error || undefined} data-selected={seq === located || undefined}
              onKeyDown={event => {
                if (!isPlainKey(event)) return;
                const button = event.currentTarget;
                const next = event.key === "ArrowUp" ? button.previousElementSibling : event.key === "ArrowDown" ? button.nextElementSibling
                  : event.key === "Home" ? button.parentElement?.firstElementChild : event.key === "End" ? button.parentElement?.lastElementChild : null;
                if (!["ArrowUp", "ArrowDown", "Home", "End"].includes(event.key)) return;
                event.preventDefault();
                if (next instanceof HTMLButtonElement) next.focus();
              }} onClick={() => { setMode("closed"); onLocate(seq); }}>
              <span className="mono">#{seq}</span>
              <span className="truncate">{name}{error && " · error"}{preview && ` · ${preview}`}</span>
              <span className="mono">{time(ms)}</span>
            </button>;
          })}
        </div>
      )}
    </div>}
  </div>;
}
