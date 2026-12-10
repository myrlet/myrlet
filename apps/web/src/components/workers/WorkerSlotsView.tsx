/**
 * Projection 2: Read-Only `Worker Slots` Swimlanes.
 *
 * Left rail: Staging (`Held / Queued`) with explicit blocker or capability reasons.
 * Right lanes: One horizontal lane per Worker showing online state, Host/ID,
 * labeled default backend/model, `occupied / total slots`, live `Dispatched`
 * cards seated in occupied slots, and dashed `Slot N · Idle` cells.
 *
 * Strictly non-draggable (no grab handles or drag-to-assign affordances) to
 * preserve read-only truthfulness.
 */

import { useMemo } from "react";
import { Clock, Cpu, Lock, Plus, Server } from "lucide-react";

import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { EXECUTOR_KIND_LABELS, formatDuration, formatProgressCounts, formatRelativeTime } from "../../format";
import { shortId } from "../../model/shortId";
import { taskDisplayTitle } from "../../model/taskDisplay";
import { isWorkerOnline, workerLabel } from "../../model/workerPresence";

export interface WorkerSlotsViewProps {
  readonly tasks: readonly SnapshotTaskSummary[];
  readonly workers: readonly WorkerRecord[];
  readonly selectedTaskId: string | null;
  readonly selectedWorkerId: string | null;
  readonly onSelectTask: (taskId: string) => void;
  readonly onSelectWorker: (workerId: string) => void;
  readonly onPairWorker?: () => void;
}

function relatedTaskIdsFor(
  selectedTaskId: string | null,
  tasks: readonly SnapshotTaskSummary[],
): ReadonlySet<string> {
  if (selectedTaskId === null) return new Set();
  const byId = new Map(tasks.map((task) => [task.id, task]));
  const selected = byId.get(selectedTaskId);
  if (!selected) return new Set();
  const related = new Set<string>([selectedTaskId]);
  if (selected.parentTaskId) related.add(selected.parentTaskId);
  if (selected.sourceTaskId) related.add(selected.sourceTaskId);
  for (const dep of selected.dependencies) related.add(dep);
  for (const task of tasks) {
    if (
      task.parentTaskId === selectedTaskId ||
      task.sourceTaskId === selectedTaskId ||
      task.dependencies.includes(selectedTaskId)
    ) {
      related.add(task.id);
    }
  }
  return related;
}

export function WorkerSlotsView({
  tasks,
  workers,
  selectedTaskId,
  selectedWorkerId,
  onSelectTask,
  onSelectWorker,
  onPairWorker,
}: WorkerSlotsViewProps) {
  const stagingTasks = useMemo(
    () =>
      tasks
        .filter((task) => task.status === "held" || task.status === "queued")
        .sort((a, b) => (a.status === b.status ? b.updatedAtMs - a.updatedAtMs : a.status === "held" ? -1 : 1)),
    [tasks],
  );

  const dispatchedByWorker = useMemo(() => {
    const map = new Map<string, SnapshotTaskSummary[]>();
    for (const task of tasks) {
      if (task.status !== "dispatched" || !task.claimedWorkerId) continue;
      const list = map.get(task.claimedWorkerId) ?? [];
      list.push(task);
      map.set(task.claimedWorkerId, list);
    }
    return map;
  }, [tasks]);

  const sortedWorkers = useMemo(
    () =>
      [...workers].sort((a, b) => {
        const aOnline = isWorkerOnline(a) ? 0 : 1;
        const bOnline = isWorkerOnline(b) ? 0 : 1;
        if (aOnline !== bOnline) return aOnline - bOnline;
        return workerLabel(a).localeCompare(workerLabel(b));
      }),
    [workers],
  );

  const relatedIds = useMemo(
    () => relatedTaskIdsFor(selectedTaskId, tasks),
    [selectedTaskId, tasks],
  );

  return (
    <section
      className="worker-slots-view"
      aria-label="Worker slots fleet swimlanes"
    >
      {/* Left rail: Staging (Held / Queued) */}
      <aside className="worker-slots-staging" aria-label="Staging held and queued tasks">
        <header className="worker-slots-rail-head">
          <span className="worker-slots-rail-title">Staging</span>
          <span className="worker-slots-rail-sub tabular">
            Held / Queued · {stagingTasks.length}
          </span>
        </header>

        {stagingTasks.length === 0 ? (
          <div className="worker-slots-empty">
            No held or queued Tasks in the current scope.
          </div>
        ) : (
          <div className="worker-slots-staging-list">
            {stagingTasks.map((task) => {
              const isHeld = task.status === "held";
              const isSelected = selectedTaskId === task.id;
              const isRelated = relatedIds.has(task.id);
              const reason = isHeld
                ? task.blockedBy.length > 0
                  ? `Blocked by ${task.blockedBy
                      .slice(0, 2)
                      .map((dep) => shortId(dep.taskId))
                      .join(", ")}${task.blockedBy.length > 2 ? ` +${task.blockedBy.length - 2}` : ""}`
                  : "Waiting on prerequisites"
                : "Waiting for available slot";

              return (
                <button
                  key={task.id}
                  type="button"
                  className="slot-task-card slot-task-card-staging"
                  data-task-id={task.id}
                  data-status={task.status}
                  data-selected={isSelected || undefined}
                  data-related={selectedTaskId !== null && isRelated && !isSelected ? "true" : undefined}
                  data-dimmed={selectedTaskId !== null && !isRelated ? "true" : undefined}
                  onClick={() => onSelectTask(task.id)}
                >
                  <div className="slot-task-head">
                    <span className="slot-task-chip" data-status={task.status}>
                      {isHeld ? (
                        <Lock size={11} strokeWidth={1.85} aria-hidden="true" />
                      ) : (
                        <Clock size={11} strokeWidth={1.85} aria-hidden="true" />
                      )}
                      <span>{isHeld ? "Held" : "Queued"}</span>
                    </span>
                    <span className="slot-task-space">{task.spaceId}</span>
                  </div>
                  <div className="slot-task-title">{taskDisplayTitle(task)}</div>
                  <div className="slot-task-banner" data-status={task.status}>
                    {reason}
                  </div>
                </button>
              );
            })}
          </div>
        )}
      </aside>

      {/* Right lanes: One horizontal swimlane per Worker */}
      <div className="worker-slots-lanes">
        <div className="worker-slots-lanes-bar">
          <span className="worker-slots-lanes-heading">
            Workers ({sortedWorkers.length})
          </span>
          {onPairWorker ? (
            <button
              type="button"
              className="worker-slots-pair-btn"
              onClick={onPairWorker}
            >
              <Plus size={13} strokeWidth={2} aria-hidden="true" />
              <span>Pair a Worker</span>
            </button>
          ) : null}
        </div>

        {sortedWorkers.length === 0 ? (
          <div className="worker-slots-empty">
            No Workers enrolled yet. Pair a Worker to observe live slot capacity.
          </div>
        ) : (
          <div className="worker-slots-lane-list">
            {sortedWorkers.map((worker) => {
              const online = isWorkerOnline(worker);
              const totalSlots = worker.inventory?.slots ?? 0;
              const liveTasks = dispatchedByWorker.get(worker.workerId) ?? [];
              const occupiedCount = Math.max(liveTasks.length, worker.activeTasks);
              const idleCount = Math.max(0, totalSlots - liveTasks.length);
              const primaryExecutor = worker.inventory?.executors[0] ?? null;
              const backendLabel = primaryExecutor
                ? EXECUTOR_KIND_LABELS[primaryExecutor.kind]
                : null;
              const defaultModel = primaryExecutor?.models[0] ?? null;
              const isWorkerSelected = selectedWorkerId === worker.workerId;

              return (
                <article
                  key={worker.workerId}
                  className="worker-lane"
                  data-online={online}
                  data-selected={isWorkerSelected || undefined}
                >
                  <button
                    type="button"
                    className="worker-lane-header"
                    onClick={() => onSelectWorker(worker.workerId)}
                    aria-label={`Inspect Worker ${workerLabel(worker)}`}
                  >
                    <div className="worker-lane-identity">
                      <span
                        className="connection-dot"
                        data-state={online ? "online" : "offline"}
                        aria-hidden="true"
                      />
                      <span className="worker-lane-name">{workerLabel(worker)}</span>
                      <span className="worker-lane-field">
                        <span className="worker-lane-field-label">Host</span>
                        <span className="mono">{worker.workerId}</span>
                      </span>
                      {backendLabel ? (
                        <span className="worker-lane-field">
                          <span className="worker-lane-field-label">Backend</span>
                          <span>{backendLabel}</span>
                        </span>
                      ) : null}
                      {defaultModel ? (
                        <span className="worker-lane-field">
                          <span className="worker-lane-field-label">Model</span>
                          <span className="mono">{defaultModel}</span>
                        </span>
                      ) : null}
                    </div>
                    <div className="worker-lane-capacity tabular">
                      <Server size={12} strokeWidth={1.75} aria-hidden="true" />
                      <span>
                        {occupiedCount} / {totalSlots} slots
                      </span>
                    </div>
                  </button>

                  <div className="worker-lane-slots">
                    {liveTasks.map((task, idx) => {
                      const isSelected = selectedTaskId === task.id;
                      const isRelated = relatedIds.has(task.id);
                      const summary = task.progressSummary;
                      const pct =
                        summary && summary.totalSteps > 0
                          ? Math.round((summary.resolvedSteps / summary.totalSteps) * 100)
                          : null;
                      const elapsed =
                        Number.isFinite(task.createdAtMs)
                          ? formatDuration(task.createdAtMs, Date.now())
                          : null;

                      return (
                        <button
                          key={task.id}
                          type="button"
                          className="slot-task-card slot-task-card-live"
                          data-task-id={task.id}
                          data-status="dispatched"
                          data-selected={isSelected || undefined}
                          data-related={
                            selectedTaskId !== null && isRelated && !isSelected ? "true" : undefined
                          }
                          data-dimmed={
                            selectedTaskId !== null && !isRelated ? "true" : undefined
                          }
                          onClick={() => onSelectTask(task.id)}
                        >
                          <div className="slot-task-head">
                            <span className="slot-task-chip" data-status="dispatched">
                              <Cpu size={11} strokeWidth={1.85} aria-hidden="true" />
                              <span>Slot {idx + 1} · Dispatched</span>
                            </span>
                            <span className="slot-task-space">{task.spaceId}</span>
                          </div>
                          <div className="slot-task-title">{taskDisplayTitle(task)}</div>
                          <div className="slot-task-meta tabular">
                            {task.executorKind ? (
                              <span className="atlas-meta-token">
                                {EXECUTOR_KIND_LABELS[task.executorKind]}
                              </span>
                            ) : null}
                            {summary && summary.totalSteps > 0 ? (
                              <span className="atlas-meta-token">
                                {formatProgressCounts(summary)} steps
                              </span>
                            ) : null}
                            {elapsed ? (
                              <span className="atlas-meta-token">{elapsed}</span>
                            ) : null}
                            <span className="atlas-meta-token">
                              {formatRelativeTime(task.updatedAtMs)}
                            </span>
                          </div>
                          {pct !== null ? (
                            <div className="slot-task-progress" aria-hidden="true">
                              <span
                                className="slot-task-progress-fill"
                                style={{ width: `${pct}%` }}
                              />
                            </div>
                          ) : null}
                        </button>
                      );
                    })}

                    {Array.from({ length: idleCount }, (_, i) => (
                      <div
                        key={`idle-${worker.workerId}-${i}`}
                        className="slot-idle-cell"
                        aria-label={`Slot ${liveTasks.length + i + 1} idle`}
                      >
                        <span className="slot-idle-label">
                          Slot {liveTasks.length + i + 1} · Idle
                        </span>
                      </div>
                    ))}
                  </div>
                </article>
              );
            })}
          </div>
        )}
      </div>
    </section>
  );
}
