import { useDispatchFacts } from "../../state/DispatchContext";
import { useTaskCardFacts } from "../../state/TaskCardFacts";
import { compareSlotOrder } from "../../model/taskRouting";
import { workerLabel } from "../../model/workerPresence";
import { Tooltip } from "../../shared/ui/Tooltip";
import { formatCompactDateTime, formatDuration } from "../../format";
import type { SnapshotTaskSummary } from "../../api/types";

type Interval = { start: number; end: number; state: "Running" | "Idle" | "Failed"; task: SnapshotTaskSummary; round: number };

const ticks = [0, 25, 50, 75, 100];

/** Only the bar geometry is clipped. The tooltip describes the original interval. */
function SlotSegment({ interval, since, now, onOpen }: {
  interval: Interval; since: number; now: number; onOpen?: (id: string) => void;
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
      {state === "Running" && <span className="truncate">{handle}</span>}
    </button>
  </Tooltip>;
}

export function SlotTimeline({ tasks }: { tasks: readonly SnapshotTaskSummary[] }) {
  const { observations, hours, setHours, inspect, byId } = useDispatchFacts();
  const { factsById, workerById, nowMs: now = Date.now() } = useTaskCardFacts();
  const duration = hours * 3600000, since = now - duration;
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
      if (end >= since) {
        const failed = r.number === t.rounds.observed && facts?.failed && facts.updatedAtMs >= t.updatedAtMs;
        intervals.push({ start: r.startedAtMs, end, state: "Running", task, round: r.number });
        if (failed) intervals.push({ start: r.startedAtMs, end, state: "Failed", task, round: r.number });
      }
      const next = rows[i + 1]?.startedAtMs ?? (t.status === "idle" ? now : null);
      if (r.reason === "idle" && next && next > end && next > since && end < now) {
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
  return <section className="slot-timeline" aria-label="Slot timeline">
    <div className="timeline-tools">
      <button aria-expanded={!!hours} onClick={() => setHours(hours ? 0 : 2)}>{hours ? "▾" : "▸"} Timeline</button>
      {!!hours && <>{[2, 12].map(h => <button key={h} aria-pressed={hours === h} onClick={() => setHours(h)}>{h}h</button>)}
        <span className="timeline-key"><i>Running</i><i>Idle</i><i>Failed</i></span></>}
    </div>
    {!!hours && (!lanes.size ? <p className="hub-empty-hint">No recorded slot intervals in this window.</p> :
      <>
      <div className="timeline-axis">
        <span>Loaded slots</span>
        <div>{ticks.map(tick => <time key={tick} style={{ left: `${tick}%` }}>
          {tick === 100 ? "now" : formatCompactDateTime(since + duration * tick / 100).slice(-5)}
        </time>)}</div>
      </div>
      {ordered.map(({key, intervals, name, slotId}) => (
        <div className="timeline-lane" key={key}>
          <span className="truncate" title={key}>{name} · {slotId.replace("slot-", "S")}</span>
          <div>{intervals.map(interval =>
            <SlotSegment key={`${interval.task.id}-${interval.round}-${interval.state}`} interval={interval}
              since={since} now={now} onOpen={inspect} />)}
          </div>
        </div>
      ))}
      </>)}
  </section>;
}
