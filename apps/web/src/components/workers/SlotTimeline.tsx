import { useDispatchFacts } from "../../state/DispatchContext";
import { useTaskCardFacts } from "../../state/TaskCardFacts";
import { workerLabel } from "../../model/workerPresence";
import { formatCompactDateTime } from "../../format";
import type { SnapshotTaskSummary } from "../../api/types";

type Interval = { start: number; end: number; state: "Running" | "Idle" | "Failed"; task: SnapshotTaskSummary; round: number };

export function SlotTimeline({ tasks }: { tasks: readonly SnapshotTaskSummary[] }) {
  const { observations, hours, setHours, inspect } = useDispatchFacts();
  const { factsById, workers, nowMs: now = Date.now() } = useTaskCardFacts();
  const duration = hours * 3600000, since = now - duration;
  const lanes = new Map<string, Interval[]>();
  if (hours) for (const t of tasks) {
    if (!t.claimedWorkerId || !t.slotId) continue;
    const rows = observations.get(t.id)?.rounds;
    if (!rows) continue;
    const key = `${t.claimedWorkerId}/${t.slotId}`;
    const intervals = lanes.get(key) ?? [];
    for (const [i, r] of rows.entries()) {
      const end = r.endedAtMs ?? (t.rounds.current === r.number ? now : null);
      if (end == null || r.startedAtMs > now) continue;
      const facts = factsById.get(t.id);
      if (end >= since) {
        const failed = r.number === t.rounds.observed && facts?.failed && facts.updatedAtMs >= t.updatedAtMs;
        intervals.push({ start: Math.max(since, r.startedAtMs), end: Math.min(now, end), state: "Running", task: t, round: r.number });
        if (failed) intervals.push({ start: Math.min(now, end), end, state: "Failed", task: t, round: r.number });
      }
      const next = rows[i + 1]?.startedAtMs ?? (t.status === "idle" ? now : null);
      if (r.reason === "idle" && next && next > end && next > since) {
        intervals.push({ start: Math.max(since, end), end: Math.min(now, next), state: "Idle", task: t, round: r.number });
      }
    }
    if (intervals.length) lanes.set(key, intervals);
  }
  return <section className="slot-timeline" aria-label="Slot timeline">
    <div className="timeline-tools">
      <button aria-expanded={!!hours} onClick={() => setHours(hours ? 0 : 2)}>{hours ? "▾" : "▸"} Timeline</button>
      {!!hours && <>{[2, 12].map(h => <button key={h} aria-pressed={hours === h} onClick={() => setHours(h)}>{h}h</button>)}
        <span>{formatCompactDateTime(since)} – now · Loaded slots</span>
        <span className="timeline-key"><i>Running</i><i>Idle</i><i>Failed</i></span></>}
    </div>
    {!!hours && (!lanes.size ? <p className="hub-empty-hint">No recorded slot intervals in this window.</p> :
      Array.from(lanes, ([key, intervals]) => {
        const t = intervals[0].task;
        const name = workerLabel(workers.find(w => w.workerId === t.claimedWorkerId)) || t.claimedWorkerId;
        return <div className="timeline-lane" key={key}>
          <span className="truncate" title={key}>{name} · {t.slotId?.replace("slot-", "S")}</span>
          <div>{intervals.map(({start, end, state, task, round}) =>
            <button key={`${task.id}-${round}-${state}`} data-state={state} onClick={() => inspect?.(task.id)}
              title={`${task.title} · R${round} · ${state} · ${formatCompactDateTime(start)} – ${formatCompactDateTime(end)}`}
              style={{ left: `${100 * (start - since) / duration}%`, width: `${100 * (end - start) / duration}%` }} />)}</div>
        </div>;
      }))}
  </section>;
}
