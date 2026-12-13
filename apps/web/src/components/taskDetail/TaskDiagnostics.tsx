import { useEffect, useState } from "react";
import { ArrowRight, Check, ChevronRight, GitBranch, TriangleAlert, X } from "lucide-react";
import type { SnapshotTaskSummary, TaskRecord, TaskTreeResponse, WorkerRecord } from "../../api/types";
import { formatDuration, formatProgressCounts, formatRelativeTime } from "../../format";
import { shortId } from "../../model/shortId";
import { matchCapabilities } from "../../model/taskRouting";
import { progressSummaryOf } from "../../model/taskProgress";
import { useTaskCardFacts } from "../../state/TaskCardFacts";
import { TaskStatusBadge } from "../StatusBadge";

export function CapabilityDiagnostic({ required, workers, onInspect }: {
  required: readonly string[];
  workers: readonly WorkerRecord[];
  onInspect?: () => void;
}) {
  if (!required.length) return null;
  const { eligible, missing } = matchCapabilities(workers, required);
  if (eligible.length) return null;
  const title = missing.length ? "Missing capability" : "No matching Worker";
  return (
    <section className="task-diagnostic" data-tone="warning" aria-label={title}>
      <h3><TriangleAlert size={14} aria-hidden="true" />{title}</h3>
      <p>No online Worker satisfies all required capabilities.</p>
      <div className="capability-diff">
        {required.map(cap => {
          const absent = missing.includes(cap);
          const Icon = absent ? X : Check;
          return <span className="capability-diff-chip" data-missing={absent} key={cap}>
            <Icon size={12} aria-hidden="true" />
            <span className="visually-hidden">{absent ? "Missing" : "Reported"} </span>{cap}
          </span>;
        })}
        {onInspect && <button className="task-section-link" type="button" onClick={onInspect}>
          Inspect workers <ArrowRight size={12} aria-hidden="true" />
        </button>}
      </div>
    </section>
  );
}

export function BlockerDiagnostic({ task, tree, snapshots, labels, onSelect, connected }: {
  task: TaskRecord;
  tree: TaskTreeResponse | null;
  snapshots: readonly SnapshotTaskSummary[];
  labels?: ReadonlyMap<string, string>;
  onSelect?: (id: string) => void;
  connected: boolean;
}) {
  const { factsById, workerById } = useTaskCardFacts();
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!connected) return;
    const timer = window.setInterval(() => setNow(Date.now()), 10000);
    return () => window.clearInterval(timer);
  }, [connected]);
  const blockers = task.blockedBy.filter(dep => dep.status !== "finished");
  if (!blockers.length) return null;
  const title = `Blocked by ${blockers.length} upstream ${blockers.length === 1 ? "task" : "tasks"}`;
  const summaries = new Map(snapshots.map(t => [t.id, t]));
  const records = new Map(tree?.tasks.map(t => [t.id, t]));
  return (
    <section className="task-diagnostic" aria-label={title}>
      <h3><GitBranch size={14} aria-hidden="true" />{title}</h3>
      <p>Releases automatically when all prerequisites finish.</p>
      {blockers.map(({ taskId: id, status }) => {
        const record = records.get(id);
        const snapshot = summaries.get(id);
        const latest = record && (!snapshot || record.updatedAtMs > snapshot.updatedAtMs) ? record : snapshot;
        const name = snapshot?.title || record?.task.title || tree?.related.find(t => t.id === id)?.title || labels?.get(id);
        const progress = latest && progressSummaryOf(latest);
        const cached = factsById.get(id);
        const started = record?.run?.startedAtMs ?? cached?.startedAtMs;
        const ended = record?.run?.endedAtMs ?? cached?.endedAtMs;
        const worker = latest?.claimedWorkerId ? workerById.get(latest.claimedWorkerId) : null;
        const hasSteps = progress && progress.totalSteps > 0;
        const running = connected && status === "dispatched" && ended == null && worker?.online !== false;
        const time = hasSteps && running && started != null ? formatDuration(started, now)
          : latest ? formatRelativeTime(latest.updatedAtMs, now) : null;
        return <button className="blocker-link" type="button" key={id} title={id}
          disabled={!onSelect} onClick={() => onSelect?.(id)}>
          <span className="blocker-main">
            <TaskStatusBadge state={{ kind: "execution", status }} compact />
            <span className="truncate">{name || shortId(id)}</span>
            {(hasSteps || time) && <span className="blocker-progress">
              {[hasSteps && `${formatProgressCounts(progress)} steps`, time].filter(Boolean).join(" · ")}
            </span>}
          </span>
          {name && <span className="mono blocker-id">{shortId(id)}</span>}
          <ChevronRight size={14} aria-hidden="true" />
        </button>;
      })}
    </section>
  );
}
