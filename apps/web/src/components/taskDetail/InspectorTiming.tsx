import { useMemo, useState } from "react";
import type { ActivityItem, RoundSummary, TaskRecord } from "../../api/types";
import { activityTiming } from "../../model/activityTiming";
import { formatDuration } from "../../format";
import { useTaskCardFacts } from "../../state/TaskCardFacts";
import { formatDuration as shortDuration } from "./activityFacts";

function time(ms: number | null) {
  if (ms == null) return "—";
  return ms < 10000 ? shortDuration(ms) : formatDuration(0, ms);
}

export function InspectorTiming({ task, rounds, items, onLocate, located }: {
  task: TaskRecord; rounds: readonly RoundSummary[]; items: readonly ActivityItem[];
  onLocate: (seq: number) => void; located: number | null;
}) {
  const { nowMs = Date.now() } = useTaskCardFacts();
  const { spans, calls } = useMemo(() => activityTiming(task, rounds, items, nowMs), [task, rounds, items, nowMs]);
  const [preview, setPreview] = useState<number | null>(null);
  const target = calls.find(c => c.seq === (preview ?? located));
  const tabStop = calls.some(c => c.seq === located) ? located : calls[0]?.seq;
  const peak = calls.reduce((max, c) => Math.max(max, c.ms), 0);
  const untimed = !calls.length && items.some(item => item.kind === "toolCall");
  if (!untimed && !spans.some(s => s.ms != null)) return null;
  return <div className="inspector-timing">
    <div className="inspector-time">
      {spans.map(span => <span key={span.key} title={span.detail} data-span={span.key}>
        {span.label} <strong>{time(span.ms)}</strong>
      </span>)}
      <small>Reported totals · LLM reasoning only</small>
    </div>
    <div className="time-track" aria-hidden title="Reported durations may overlap">
      {spans.map(s => s.ms != null && s.ms > 0 ? <i key={s.key} data-span={s.key} style={{ flexGrow: s.ms }} /> : null)}
    </div>
    {untimed && <div className="operator-caption">Tool durations not reported</div>}
    {calls.length > 0 && <>
      <div className="operator-caption">
        <span>Tool duration · {calls.length} timed {calls.length === 1 ? "call" : "calls"}</span>
        <span className="truncate">{target ? `${target.name} #${target.seq} · ${time(target.ms)}` : `Peak ${time(peak)}`}</span>
      </div>
      <div className="operator-bars" role="group" aria-label="Tool durations" onPointerLeave={() => setPreview(null)}>
        {calls.map(({ seq, name, ms, error }) => {
          const label = `Jump to ${name} #${seq} · ${time(ms)}${error ? " · error" : ""}`;
          return <button type="button" key={seq} title={label} aria-label={label} data-tool={seq}
            tabIndex={seq === tabStop ? 0 : -1}
            data-error={error || undefined} data-selected={seq === located || undefined}
            onFocus={() => setPreview(seq)} onBlur={() => setPreview(null)} onPointerEnter={() => setPreview(seq)}
            onKeyDown={event => {
              const button = event.currentTarget;
              const next = event.key === "ArrowLeft" ? button.previousElementSibling : event.key === "ArrowRight" ? button.nextElementSibling
                : event.key === "Home" ? button.parentElement?.firstElementChild : event.key === "End" ? button.parentElement?.lastElementChild : null;
              if (next instanceof HTMLButtonElement) { event.preventDefault(); next.focus(); }
            }} onClick={() => onLocate(seq)}>
            <i style={{ height: `${peak ? ms * 100 / peak : 0}%` }} />
          </button>;
        })}
      </div>
    </>}
  </div>;
}
