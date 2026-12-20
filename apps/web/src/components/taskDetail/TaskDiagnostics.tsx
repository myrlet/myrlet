import { useEffect, useState } from "react";
import { ArrowRight, Check, ChevronRight, GitBranch, TriangleAlert, X } from "lucide-react";
import type { SnapshotTaskSummary, TaskRecord, TaskTreeResponse, WorkerRecord } from "../../api/types";
import { DEPENDENCY_LABELS, formatCount, formatDuration, slotLabel } from "../../format";
import { cancelAnswer, selectTaskPresentation } from "../../model/taskPresentation";
import { shortId } from "../../model/shortId";
import { matchCapabilities } from "../../model/taskRouting";
import { useTaskCardFacts } from "../../state/TaskCardFacts";
import { workerLabel } from "../../model/workerPresence";
import { HarnessGlyph, harnessName } from "../workers/WorkerInventory";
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
  const blockers = task.blockedBy;
  if (!blockers.length) return null;
  const title = `Blocked by ${blockers.length} upstream ${blockers.length === 1 ? "task" : "tasks"}`;
  const shared = blockers.every(dep => dep.condition === blockers[0].condition) ? blockers[0].condition : null;
  const summaries = new Map(snapshots.map(t => [t.id, t]));
  const records = new Map(tree?.tasks.map(t => [t.id, t]));
  return (
    <section className="task-diagnostic" aria-label={title}>
      <h3><GitBranch size={14} aria-hidden="true" />{title}</h3>
      {blockers.some(dep => dep.status === "cancelled") && <p>A cancelled prerequisite still blocks this task.</p>}
      {shared && <p>{shared === "idle"
        ? "Each upstream task must finish or have a round settle as Idle."
        : blockers.length === 1 ? "The upstream task must finish." : "Each upstream task must finish."}</p>}
      {blockers.map(({ taskId: id, status, condition }) => {
        const record = records.get(id);
        const snapshot = summaries.get(id);
        const latest = record && (!snapshot || record.updatedAtMs > snapshot.updatedAtMs) ? record : snapshot;
        const latestName = latest && ("task" in latest ? latest.task.title : latest.title);
        const name = latestName || snapshot?.title || record?.task.title ||
          tree?.related.find(t => t.id === id)?.title || labels?.get(id);
        const presentation = latest
          ? selectTaskPresentation(latest, { factsById, workerById, nowMs: now })
          : null;
        const cached = factsById.get(id);
        const started = record?.run?.startedAtMs ?? cached?.startedAtMs;
        const ended = record?.run?.endedAtMs ?? cached?.endedAtMs;
        const worker = latest?.claimedWorkerId ? workerById.get(latest.claimedWorkerId) : null;
        const hasSteps = presentation != null && presentation.progress.knownSteps > 0;
        const running = connected && status === "running" && ended == null && worker?.online !== false;
        const time = hasSteps && running && started != null ? formatDuration(started, now)
          : presentation ? presentation.relativeTime : null;
        const progress = [
          worker && workerLabel(worker),
          latest?.slotId && latest.claimReleasedAtMs === null && slotLabel(latest.slotId),
          hasSteps && `${formatCount(presentation!.progress.completedSteps)}/${formatCount(presentation!.progress.knownSteps)} steps`,
          time,
        ].filter(Boolean).join(" · ");
        return <button className="blocker-link" type="button" data-relation-id={id} key={id} title={id}
          disabled={!onSelect} onClick={() => onSelect?.(id)}>
          <span className="blocker-main">
            <TaskStatusBadge state={{ kind: "execution", status }} compact />
            <span className="blocker-name">{name || shortId(id)}</span>
            {!shared && <span className="blocker-condition">Requires {DEPENDENCY_LABELS[condition]}</span>}
            {(progress || latest?.executorKind) && <span className="blocker-progress tabular">
              {latest?.executorKind && <span className="worker-harness-pill-icon" role="img"
                aria-label={harnessName(latest.executorKind)} title={harnessName(latest.executorKind)}>
                <HarnessGlyph kind={latest.executorKind} />
              </span>}
              {progress}
            </span>}
          </span>
          {name && <span className="mono blocker-id">#{id.slice(-6)}</span>}
          <ChevronRight size={14} aria-hidden="true" />
        </button>;
      })}
    </section>
  );
}

export function CancellationDiagnostic({ task }: { task: TaskRecord }) {
  return (
    <div className="task-diagnostic cancellation-diagnostic">
      <h3>{cancelAnswer(task.cancelState)}</h3>
      {task.cancelReason && <p>{task.cancelReason}</p>}
      {task.claimedWorkerId !== null && task.claimReleasedAtMs === null && (
        <p>Claim protected: it is not released until the Worker proves the execution is gone.</p>
      )}
    </div>
  );
}
