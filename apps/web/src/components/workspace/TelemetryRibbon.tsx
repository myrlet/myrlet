import type { SnapshotTaskSummary } from "../../api/types";
import { useDispatchFacts } from "../../state/DispatchContext";
import { liveActiveMs, type Sample, type slotMix } from "../../model/dispatch";
import { useTaskCardFacts } from "../../state/TaskCardFacts";

/** Time is summed per execution. Cancelled work has no reliable end in older snapshots. */
export function scopeTelemetry(tasks: readonly SnapshotTaskSummary[], now: number, observations?: ReadonlyMap<string, Sample>) {
  let active = 0, wall = 0, read = 0, input = 0, done = 0, total = 0;
  for (const task of tasks) {
    if (task.kind !== "execution" || task.status === "draft") continue;
    total++;
    if (task.status === "finished") done++;
    const { usage } = task.rounds;
    const activeMs = liveActiveMs(task, observations?.get(task.id), now);
    if (usage?.inputTokens != null && usage.cacheReadTokens != null) {
      read += usage.cacheReadTokens;
      input += usage.inputTokens + usage.cacheReadTokens + (usage.cacheWriteTokens ?? 0);
    }
    const end = task.status === "finished" || task.status === "cancelled" ? task.finishedAtMs : now;
    if (end == null || end < task.createdAtMs + activeMs) continue;
    wall += end - task.createdAtMs;
    active += activeMs;
  }
  return { done, total, active: wall ? active / wall : null, cache: input ? read / input : null };
}

export function SlotTicks({ mix }: { mix: ReturnType<typeof slotMix> }) {
  if (!mix.slots) return null;
  return <span className="telemetry-slot-grid" role="img" aria-label={mix.label} title={mix.label}>
    {(["running", "idle", "other", "free"] as const).map(state => mix[state] > 0 && (mix.slots <= 16
      ? Array.from({ length: mix[state] }, (_, i) => <i key={`${state}-${i}`} data-state={state} />)
      : <i key={state} data-state={state} style={{ flex: mix[state] }} />))}
  </span>;
}

export function TelemetryRibbon({ mix, tasks }: { mix: ReturnType<typeof slotMix>; tasks: readonly SnapshotTaskSummary[] }) {
  const { done, total, active, cache } = scopeTelemetry(tasks, useTaskCardFacts().nowMs ?? Date.now(), useDispatchFacts().observations);
  return <div className="telemetry-ribbon" aria-label="Dispatch telemetry">
    <span className="telemetry-item" title={`All schedulable Workers · ${mix.label}`}>
      {mix.slots ? `${mix.occupied}/${mix.slots} slots` : "Slots —"}<SlotTicks mix={mix} />
    </span>
    <span className="telemetry-item telemetry-time" title="Measured Round active time / total Task wall time in scope. Remaining time includes queue and idle waits.">
      <span>Time split</span>
      {active != null && <span className="telemetry-split" aria-hidden><i style={{ width: `${active * 100}%` }} /></span>}
      {active == null ? "—" : `${Math.round(active * 100)}% active`}
    </span>
    <span className="telemetry-item telemetry-progress" title="Finished / loaded executions in scope, excluding drafts">
      {total > 0 && <svg width="18" height="18" viewBox="0 0 18 18" className="telemetry-ring" aria-hidden>
        <circle cx="9" cy="9" r="7" stroke="var(--border-default)" />
        <circle cx="9" cy="9" r="7" pathLength="100" stroke="var(--status-online-fg)" strokeDasharray={`${100 * done / total} 100`} transform="rotate(-90 9 9)" />
      </svg>}
      {total ? `${done}/${total} done` : "No Tasks"}
    </span>
    {cache != null && <span className="telemetry-item" title="Cache reads / reported input, including cache writes">Cache {Math.round(cache * 100)}%</span>}
  </div>;
}
