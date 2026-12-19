import { useLayoutEffect, useRef, useState } from "react";
import { concurrency } from "../../model/concurrency";
import { chatHeader } from "../../model/chatHeader";
import { useDispatchFacts } from "../../state/DispatchContext";
import { useTaskCardFacts } from "../../state/TaskCardFacts";
import { compareSlotOrder } from "../../model/taskRouting";
import { workerLabel } from "../../model/workerPresence";
import { Tooltip } from "../../shared/ui/Tooltip";
import { formatCompactDateTime, formatDuration } from "../../format";
import type { SnapshotTaskSummary } from "../../api/types";

type Interval = { settled?: boolean; start: number; end: number; state: "Running" | "Idle" | "Failed"; task: SnapshotTaskSummary; round: number };

const ticks = [0, 25, 50, 75, 100];

/** Only the bar geometry is clipped. The tooltip describes the original interval. */
function SlotSegment({ interval, since, now, onOpen, labelWidth }: {
  interval: Interval; since: number; now: number; labelWidth: number; onOpen?: (id: string) => void;
}) {
  const { task, start, end, round, state } = interval;
  const percent = (time: number) => Math.min(100, Math.max(0, 100 * (time - since) / (now - since)));
  const left = percent(state === "Failed" ? end : start);
  const handle = task.handle ? `@${task.handle}` : task.title.match(/^#\d+\b/)?.[0] ?? `#${task.id.slice(-6)}`;
  const range = `${formatCompactDateTime(start, "second")} → ${formatCompactDateTime(end, "second")}`;
  const info = `${handle} · Round ${round} · ${state}`;
  const duration = formatDuration(start, end);
  return <Tooltip label={<span className="slot-tip">
    <strong>{task.title}</strong><span>{info}</span><span>{range} · {duration}</span>
    <span>Open Task ↗</span>
  </span>}>
    <button type="button" data-state={state} onClick={() => onOpen?.(task.id)}
      aria-label={`Open ${task.title} · ${info} · ${range} · ${duration}`}
      style={{ left: `${left}%`, width: `${percent(end) - left}%` }}>
      {state === "Running" && labelWidth >= Math.max(56, handle.length * 7 + 12) && <span>{handle}</span>}
    </button>
  </Tooltip>;
}

function ConcurrencyBand({ intervals, since, now }: { intervals: Interval[]; since: number; now: number }) {
  const { points, peak } = concurrency(intervals, since, now);
  if (!peak) return null;
  const changes = points.map(p => `H${1000 * (p.time - since) / (now - since)}V${46 - 42 * p.running / peak}`);
  const path = `M0 46${changes.join("")}H1000`;
  return <div className="timeline-wave">
    <span title="Peak concurrency across loaded slot intervals">Peak {peak} running</span>
    <svg viewBox="0 0 1000 48" preserveAspectRatio="none" aria-hidden>
      <path d={`${path}V46H0Z`} fill="currentColor" opacity=".1" />
      <path d={path} fill="none" stroke="currentColor" vectorEffect="non-scaling-stroke" />
    </svg>
  </div>;
}

export function SlotTimeline({ tasks }: { tasks: readonly SnapshotTaskSummary[] }) {
  const [auto, setAuto] = useState(true);
  const axis = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  const { observations, hours, setHours, inspect, byId, messages = [] } = useDispatchFacts();
  const { factsById, workerById, nowMs: now = Date.now() } = useTaskCardFacts();
  const cutoff = now - hours * 3600000;
  const lanes = new Map<string, { key: string; id: string; name: string; slotId: string; intervals: Interval[] }>();
  if (hours) for (const t of tasks) {
    if (!t.claimedWorkerId || !t.slotId) continue;
    const task = byId.get(t.id) ?? t;
    const rows = observations.get(t.id)?.rounds;
    if (!rows) continue;
    const key = `${t.claimedWorkerId}/${t.slotId}`;
    const intervals = lanes.get(key)?.intervals ?? [];
    for (const [i, r] of rows.entries()) {
      const end = r.endedAtMs ?? (t.rounds.current === r.number ? now : null);
      if (end == null || end < r.startedAtMs || r.startedAtMs > now) continue;
      const facts = factsById.get(t.id);
      if (end >= cutoff) {
        const failed = r.number === t.rounds.observed && facts?.failed && facts.updatedAtMs >= t.updatedAtMs;
        intervals.push({ start: r.startedAtMs, end, state: "Running", settled: r.endedAtMs != null, task, round: r.number });
        if (failed) intervals.push({ start: r.startedAtMs, end, state: "Failed", task, round: r.number });
      }
      const next = rows[i + 1]?.startedAtMs ?? (t.status === "idle" ? now : null);
      if (r.reason === "idle" && next && next > end && next > cutoff && end < now) {
        intervals.push({ start: end, end: next, state: "Idle", task, round: r.number });
      }
    }
    if (intervals.length && !lanes.has(key)) {
      const id = t.claimedWorkerId;
      lanes.set(key, { key, id, name: workerLabel(workerById.get(id)) || id, slotId: t.slotId, intervals });
    }
  }
  // Snapshot order changes with activity. Keep each machine's Slots together.
  const ordered = [...lanes.values()].sort((a, b) =>
    a.name.localeCompare(b.name) || compareSlotOrder(a, b));
  const intervals = ordered.flatMap(lane => lane.intervals);
  const first = intervals.reduce((start, item) => Math.min(start, item.start), now);
  const since = auto ? Math.max(cutoff, Math.min(now - 300000, first)) : cutoff;
  const duration = now - since;
  const hasLanes = ordered.length > 0;
  useLayoutEffect(() => {
    if (!axis.current || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(([entry]) => setWidth(entry.contentRect.width));
    observer.observe(axis.current);
    return () => observer.disconnect();
  }, [hasLanes]);
  const reports = new Map<string, { at: number; label: string }[]>();
  if (hours) for (const message of messages) {
    if (!message.taskId || message.createdAtMs < since || message.createdAtMs > now) continue;
    const { label, pr } = chatHeader(message.markdown);
    if (!label) continue;
    const list = reports.get(message.taskId) ?? [];
    list.push({ at: message.createdAtMs, label: `${label}${pr ? ` · PR #${pr}` : ""}` });
    reports.set(message.taskId, list);
  }
  return <section className="slot-timeline" aria-label="Slot timeline">
    <div className="timeline-tools">
      <button aria-expanded={!!hours} onClick={() => { setAuto(true); setHours(hours ? 0 : 12); }}>{hours ? "▾" : "▸"} Timeline</button>
      {!!hours && <><button aria-pressed={auto} title="Fit loaded intervals over the last 12 hours" onClick={() => { setAuto(true); setHours(12); }}>Auto-fit</button>
        {[2, 12].map(h => <button key={h} aria-pressed={!auto && hours === h} onClick={() => { setAuto(false); setHours(h); }}>{h}h</button>)}
        <span className="timeline-key"><i>Running</i><i>Idle</i><i>Failed</i></span></>}
    </div>
    {!!hours && (!lanes.size ? <p className="hub-empty-hint">No recorded slot intervals in this window.</p> :
      <>
      <ConcurrencyBand intervals={intervals} since={since} now={now} />
      <div className="timeline-axis">
        <span>Loaded slots</span>
        <div ref={axis}>{ticks.map(tick => <time key={tick} style={{ left: `${tick}%` }}>
          {tick === 100 ? "now" : formatCompactDateTime(since + duration * tick / 100).slice(-5)}
        </time>)}</div>
      </div>
      {ordered.map(({key, intervals, name, slotId}) => {
        const markers: { x: number; taskId?: string; labels: string[] }[] = [];
        const running = intervals.filter(row => row.state === "Running").sort((a,b) => a.start - b.start);
        for (const row of running) {
          const marks = (reports.get(row.task.id) ?? []).filter(r => r.at >= row.start && r.at < row.end);
          if (row.settled) marks.push({ at: row.end, label: `Round ${row.round} ended` });
          for (const { at, label } of marks) {
            const x = (at - since) / duration;
            const text = `${label} · ${formatCompactDateTime(at, "second")} · ${row.task.title}`;
            const prior = markers.at(-1);
            if (prior && (x - prior.x) * width < 9) {
              prior.labels.push(text);
              if (prior.taskId !== row.task.id) prior.taskId = undefined;
            } else markers.push({ x, taskId: row.task.id, labels: [text] });
          }
        }
        return <div className="timeline-lane" key={key}>
          <span className="truncate" title={key}>{name} · {slotId.replace("slot-", "S")}</span>
          <div>{intervals.map(interval => {
            const start = Math.max(0, (interval.start - since) / duration);
            const next = markers.find(mark => mark.x > start);
            const end = Math.min(next?.x ?? 1, (interval.end - since) / duration);
            return <SlotSegment key={`${interval.task.id}-${interval.round}-${interval.state}`} interval={interval}
              since={since} now={now} onOpen={inspect} labelWidth={(end - start) * width} />;
          })}
            {markers.map(({ x, labels, taskId }) => <button key={`${taskId}/${labels[0]}`}
              className="timeline-event" style={{ left: `${100 * x}%` }}
              title={labels.join("\n")} aria-label={labels.join(" · ")} aria-disabled={!taskId} onClick={() => taskId && inspect?.(taskId)} />)}
          </div>
        </div>;
      })}
      </>)}
  </section>;
}
