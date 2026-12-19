import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { slotMix } from "../../model/dispatch";
import { isWorkerSchedulable } from "../../model/workerPresence";
import { tokenCount } from "../../model/triage";
import { useDispatchFacts } from "../../state/DispatchContext";

export function TelemetryRibbon({ workers, tasks }: { workers: readonly WorkerRecord[]; tasks: readonly SnapshotTaskSummary[] }) {
  const { observations } = useDispatchFacts();
  const mix = slotMix(workers, tasks);
  const reported = workers.filter(w => isWorkerSchedulable(w) && w.inventory);
  const capacity = reported.reduce((n, w) => n + w.inventory!.slots, 0);
  const occupied = Math.min(capacity, reported.reduce((n, w) => n + Math.max(0, w.activeTasks), 0));
  const completed = tasks.filter(t => t.status === "finished" || t.status === "cancelled").length;
  const known = tasks.length;
  const usage = tasks.reduce((sum, task) => {
    const total = tokenCount(task.rounds.usage);
    return total == null ? sum : sum + total;
  }, 0);
  const cacheRead = tasks.reduce((sum, task) => sum + (task.rounds.usage?.cacheReadTokens ?? 0), 0);
  const input = tasks.reduce((sum, task) => sum + (task.rounds.usage?.inputTokens ?? 0), 0);
  const cacheHit = input + cacheRead > 0 ? Math.round(cacheRead / (input + cacheRead) * 100) : null;
  const activeMs = tasks.reduce((sum, task) => sum + Math.max(0, task.rounds.activeMs), 0);
  const idleMs = tasks.reduce((sum, task) => {
    const last = observations.get(task.id)?.rounds?.at(-1);
    return sum + (task.status === "idle" && last?.endedAtMs ? Math.max(0, Date.now() - last.endedAtMs) : 0);
  }, 0);
  const totalTime = activeMs + idleMs;
  const activeWidth = totalTime > 0 ? Math.max(4, activeMs / totalTime * 100) : 0;
  const cacheLabel = cacheHit == null ? null : `Cache ${cacheHit}%`;
  return <div className="telemetry-ribbon" aria-label="Dispatch telemetry">
    <span className="telemetry-item telemetry-slots" title={mix.label}>
      <span className="telemetry-label tabular">{occupied}/{capacity || "—"} slots</span>
      {capacity > 0 && <span className="telemetry-slot-grid" aria-hidden>{Array.from({ length: Math.min(capacity, 12) }, (_, i) => {
        const state = i < mix.running ? "running" : i < mix.running + mix.idle ? "idle" : i < occupied ? "other" : "free";
        return <i key={i} data-state={state} />;
      })}</span>}
    </span>
    <span className="telemetry-rule" aria-hidden />
    <span className="telemetry-item" title={totalTime ? "Measured Round active time and observed idle wait" : "No measured Round time yet"}>
      <span className="telemetry-label">Time split</span>
      {totalTime > 0 && <span className="telemetry-split" aria-hidden><i style={{ width: `${activeWidth}%` }} /><i style={{ width: `${100 - activeWidth}%` }} /></span>}
      <span className="telemetry-note tabular">{totalTime ? `${Math.round(activeWidth)}% active` : "—"}</span>
    </span>
    <span className="telemetry-rule" aria-hidden />
    <span className="telemetry-item telemetry-progress" title={known ? `${completed}/${known} terminal Tasks` : "No Tasks loaded"}>
      <span className="telemetry-ring" style={{ "--progress": known ? completed / known : 0 } as React.CSSProperties} aria-hidden><b>{known ? `${completed}/${known}` : "—"}</b></span>
      <span className="telemetry-label">{known ? `${completed} done` : "No Tasks"}</span>
    </span>
    {cacheLabel && <><span className="telemetry-rule" aria-hidden /><span className="telemetry-item tabular" title={`${usage.toLocaleString()} reported tokens`}>{cacheLabel}</span></>}
  </div>;
}
