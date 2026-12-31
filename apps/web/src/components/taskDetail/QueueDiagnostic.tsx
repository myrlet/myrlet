import { ArrowRight, Server } from "lucide-react";
import type { TaskRecord } from "../../api/types";
import { formatDurationMs, formatTimestamp } from "../../format";
import { useEligibility } from "../../state/useAccessFacts";
import type { WorkspaceHub } from "../../state/workspaceHub";

/** A Hub eligibility read is advisory. Neither an available Slot nor a
 * scheduling decision follows from the count of compatible Workers. */
export function QueueDiagnostic({ task, hub, onInspect }: {
  task: TaskRecord;
  hub: WorkspaceHub;
  onInspect: () => void;
}) {
  const { value: fresh, previous, retry } = useEligibility(hub, task.id, task.updatedAtMs);
  const value = fresh === undefined ? previous : fresh;
  if (value === undefined) return <p role="status" className="text-muted text-sm py-2">Checking worker eligibility…</p>;
  if (!value || value.taskId !== task.id) return (
    <div role="alert" className="alert alert-error">Eligibility unavailable.
      <button type="button" className="bench-copy" onClick={retry}>Retry</button>
    </div>
  );
  const { onlineEligibleWorkerCount: count, missingCapabilities, queuedForMs,
    workerWithPreferredExecutorKindOnline } = value.diagnostics;
  const { spaceId, routing } = task.task;
  const space = hub.spaces?.find(item => item.id === spaceId)?.name ?? spaceId;
  const title = count === 0 ? "No eligible workers online" : `${count} eligible ${count === 1 ? "worker" : "workers"} online`;
  const preferences = [
    { label: "Preferred harness", name: routing.preferredExecutorKind, online: workerWithPreferredExecutorKindOnline },
  ].filter(item => item.name && item.online != null);
  return (
    <section className="queue-diagnostic" aria-label="Worker eligibility" aria-busy={fresh === undefined}>
      <header><Server size={17} aria-hidden /><h3>{title}</h3></header>
      <div className="queue-scope">
        <span title={spaceId}>{space}</span>
        {fresh === undefined && <span>Refreshing…</span>}
        {queuedForMs != null && (
          <span className="tabular" title={`Created ${formatTimestamp(task.createdAtMs)}`}>
            Queued for {formatDurationMs(queuedForMs) ?? "0s"}
          </span>
        )}
      </div>
      {!value.claimable ? <p>This task is currently unavailable to claim.</p>
        : missingCapabilities.length ? <p>Missing capabilities · {missingCapabilities.join(", ")}</p>
        : !count ? <p>Check approval, Space access, configured slots and compatible harnesses.</p>
        : <p>Eligible workers may still have all slots occupied.</p>}
      {!!preferences.length && <dl className="context-values">
        {preferences.map(({ label, name, online }) => <div key={label}>
          <dt>{label} · {name}</dt><dd>{online ? "Online match" : "No online match"}</dd>
        </div>)}
      </dl>}
      <button className="task-section-link" type="button" onClick={onInspect}>
        Inspect workers <ArrowRight size={13} aria-hidden />
      </button>
    </section>
  );
}
