import { Activity, ArrowUpRight, ListChecks } from "lucide-react";
import type { ReactNode } from "react";

import type { SnapshotTaskSummary } from "../../api/types";
import { formatCount, formatRelativeTime, formatTimestamp, slotLabel, taskStateMeta, type TaskStatusMeta } from "../../format";
import { shortId } from "../../model/shortId";
import { selectTaskPresentation } from "../../model/taskPresentation";
import { Tooltip } from "../../shared/ui/Tooltip";
import { useTaskCardFacts } from "../../state/TaskCardFacts";
import { TaskStatusBadge, TaskStatusIcon } from "../StatusBadge";
import { ModelGlyph } from "./ModelGlyph";
import { HarnessGlyph, harnessName } from "./WorkerInventory";

const QUEUE_LIMIT = 6;

/** Only break down occupancy when every reported claim is present. */
function ClaimCounts({ assignments, busy, online }: {
  assignments: readonly SnapshotTaskSummary[];
  busy: number;
  online: boolean;
}) {
  if (!online || !busy || assignments.length !== busy) return <span className="lane-count">{busy}</span>;
  const groups = new Map<TaskStatusMeta, number>();
  for (const task of assignments) {
    const meta = taskStateMeta(task.status);
    groups.set(meta, (groups.get(meta) ?? 0) + 1);
  }
  return (
    <span className="claim-counts tabular">
      {Array.from(groups, ([meta, count]) => (
        <span key={meta.label} style={{ color: `var(--status-${meta.tone}-fg)` }}>
          <TaskStatusIcon status={meta.tone} size={16} />{count} {meta.label}
        </span>
      ))}
    </span>
  );
}

function ClaimGlyph({ label, className, children }: { label: string; className: string; children: ReactNode }) {
  return (
    <Tooltip label={label}>
      <button type="button" className={className} aria-label={label} onClick={(event) => event.stopPropagation()}>
        {children}
      </button>
    </Tooltip>
  );
}

export function WorkerClaims({ assignments, tasks, busy, online, capacity, claimableTaskIds, onSelectTask }: {
  assignments: readonly SnapshotTaskSummary[];
  tasks: readonly SnapshotTaskSummary[];
  busy: number;
  online: boolean;
  capacity: number;
  claimableTaskIds: readonly string[];
  onSelectTask: (taskId: string) => void;
}) {
  const { observeCard, factsById } = useTaskCardFacts();
  const unlisted = online && capacity > 0 ? busy - assignments.length : 0;
  return (
    <section className="fleet-executions" aria-label="Occupied slots">
      <header className="worker-section-head">
        <span className="worker-section-title">Occupied slots</span>
        <ClaimCounts assignments={assignments} busy={busy} online={online} />
      </header>
      {assignments.length === 0 && busy === 0 ? (
        <p className="lane-empty">No claims</p>
      ) : (
        <ul className="worker-slot-list worker-active-task-list">
          {assignments.map((task) => {
            const facts = factsById.get(task.id);
            const model = facts && facts.updatedAtMs >= task.updatedAtMs ? facts.runModel : null;
            const { completedSteps, knownSteps } = selectTaskPresentation(task, { factsById }).progress;
            const progress = knownSteps > 0
              ? `${formatCount(completedSteps)}/${formatCount(knownSteps)}`
              : null;
            return (
              <li key={task.id} ref={observeCard} data-task-id={task.id} className="worker-slot-row worker-claim" data-slot={task.slotId ?? undefined}>
                <span className="worker-slot-identity">
                  <span className="worker-slot-label tabular" title={slotLabel(task.slotId) ?? undefined}>
                    {task.slotId ? <><span className="visually-hidden">Slot </span>{task.slotId.replace(/^slot-/, "")}</> : "—"}
                  </span>
                </span>
                <span className="worker-slot-body">
                  <button type="button" className="execution-link" onClick={() => onSelectTask(task.id)}>
                    {task.title}
                  </button>
                  <span className="execution-meta tabular">
                    <TaskStatusBadge state={task.status} />
                    {(task.executorKind || model) && (
                      <span className="claim-fact claim-model">
                        {task.executorKind && (
                          <ClaimGlyph className="slot-harness-glyph" label={`Harness · ${harnessName(task.executorKind)}`}>
                            <HarnessGlyph kind={task.executorKind} />
                          </ClaimGlyph>
                        )}
                        {model && (
                          <ClaimGlyph className="slot-model-glyph" label={`Model · ${model}`}>
                            <ModelGlyph model={model} showTitle={false} />
                          </ClaimGlyph>
                        )}
                      </span>
                    )}
                    {progress && <span className="claim-fact" title={`${progress} steps across rounds`}>
                      <ListChecks size={13} aria-hidden />{progress}<span className="visually-hidden"> steps across rounds</span>
                    </span>}
                    {task.activityCount > 0 && <span className="claim-fact" title={`${task.activityCount} events`}>
                      <Activity size={12} aria-hidden />{task.activityCount}<span className="visually-hidden"> events</span>
                    </span>}
                    <span title={`Last updated ${formatTimestamp(task.updatedAtMs)}`}>
                      {formatRelativeTime(task.updatedAtMs)}
                    </span>
                  </span>
                </span>
                <ArrowUpRight size={13} className="worker-task-row-arrow" aria-hidden="true" />
              </li>
            );
          })}
        </ul>
      )}
      {unlisted > 0 ? (
        <p className="worker-section-note">
          {`${unlisted} more claims outside the current Snapshot.`}
        </p>
      ) : null}

      {claimableTaskIds.length > 0 ? (
        <div className="worker-claimable" aria-label="Claimable queue">
          <header className="worker-section-head">
            <span className="worker-section-title">Claimable Queue</span>
            <span className="worker-section-note tabular">{claimableTaskIds.length} ready</span>
          </header>
          <ul className="worker-slot-list worker-active-task-list">
            {claimableTaskIds.slice(0, QUEUE_LIMIT).map((taskId) => {
              const matched = tasks.find((candidate) => candidate.id === taskId);
              return (
                <li key={taskId} className="worker-slot-row">
                  <span className="worker-slot-body">
                    <button type="button" className="execution-link" onClick={() => onSelectTask(taskId)}>
                      {matched?.title ?? shortId(taskId)}
                    </button>
                    <span className="execution-meta tabular">
                      <span className="mono">{shortId(taskId)}</span>
                      {matched ? (
                        <>
                          <span aria-hidden="true">·</span>
                          <span>Updated {formatRelativeTime(matched.updatedAtMs)}</span>
                        </>
                      ) : null}
                    </span>
                  </span>
                  <ArrowUpRight size={13} className="worker-task-row-arrow" aria-hidden="true" />
                </li>
              );
            })}
          </ul>
          {claimableTaskIds.length > QUEUE_LIMIT ? (
            <p className="worker-section-note">+{claimableTaskIds.length - QUEUE_LIMIT} more claimable Tasks</p>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}
