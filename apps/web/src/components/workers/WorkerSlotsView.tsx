/**
 * Projection 2: Read-Only `Worker Slots` Swimlanes.
 *
 * Staging (`Held / Queued`) is a left rail while it has work and a single top
 * strip when it is empty. Each Worker lane carries a compact identity header
 * (dot, name, Host ID, Backend and Model pills), a running/free capacity read,
 * one small segment per Slot, and only `Dispatched` Task cards.
 *
 * Slot cards render the same shared Task card content as Topology, but the
 * lane owns the button wrapper: strictly non-draggable, no grab handles, no
 * drag-to-assign affordance. Every fact and relation comes from the shared
 * presentation model and the global Snapshot relation index.
 */

import { useMemo } from "react";
import { Plus } from "lucide-react";

import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { EXECUTOR_KIND_LABELS } from "../../format";
import {
  buildTaskRelationIndex,
  compareSlotOrder,
  relatedTaskIds,
  selectTaskPresentation,
} from "../../model/taskPresentation";
import { useTaskCardFacts } from "../../state/TaskCardFacts";
import { isWorkerOnline, workerLabel } from "../../model/workerPresence";
import {
  TaskCardContent,
  slotLabel,
  taskCardAriaParts,
} from "../TaskCardContent";

export interface WorkerSlotsViewProps {
  readonly tasks: readonly SnapshotTaskSummary[];
  readonly workers: readonly WorkerRecord[];
  /** The full loaded Task set, so selection focus follows global relations. */
  readonly relationTasks?: readonly SnapshotTaskSummary[];
  readonly selectedTaskId: string | null;
  readonly selectedWorkerId: string | null;
  readonly onSelectTask: (taskId: string) => void;
  readonly onSelectWorker: (workerId: string) => void;
  readonly onPairWorker?: () => void;
}

function relatedSelection(
  selectedTaskId: string | null,
  tasks: readonly SnapshotTaskSummary[],
): ReadonlySet<string> {
  return relatedTaskIds(buildTaskRelationIndex(tasks), selectedTaskId);
}

export function WorkerSlotsView({
  tasks,
  workers,
  relationTasks,
  selectedTaskId,
  selectedWorkerId,
  onSelectTask,
  onSelectWorker,
  onPairWorker,
}: WorkerSlotsViewProps) {
  const graphTasks = relationTasks ?? tasks;

  const stagingTasks = useMemo(
    () =>
      tasks
        .filter((task) => task.status === "held" || task.status === "queued")
        .sort((a, b) => (a.status === b.status ? b.updatedAtMs - a.updatedAtMs : a.status === "held" ? -1 : 1)),
    [tasks],
  );

  const dispatchedByWorker = useMemo(() => {
    const grouped = new Map<string, SnapshotTaskSummary[]>();
    for (const task of tasks) {
      if (task.status !== "dispatched" || !task.claimedWorkerId) continue;
      const list = grouped.get(task.claimedWorkerId) ?? [];
      list.push(task);
      grouped.set(task.claimedWorkerId, list);
    }
    /* Numeric Slot order is a Worker fact, not the Snapshot's wire order. */
    for (const slots of grouped.values()) slots.sort(compareSlotOrder);
    return grouped;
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
    () => relatedSelection(selectedTaskId, graphTasks),
    [selectedTaskId, graphTasks],
  );

  const { factsById } = useTaskCardFacts();
  const presentationContext = useMemo(
    () => ({ workers, factsById, workerById: new Map(workers.map((worker) => [worker.workerId, worker] as const)) }),
    [workers, factsById],
  );

  const stagingEmpty = stagingTasks.length === 0;
  const heldCount = stagingTasks.filter(task => task.status === "held").length;

  return (
    <section
      className="worker-slots-view"
      aria-label="Worker slots fleet swimlanes"
      data-staging-empty={stagingEmpty ? "true" : undefined}
    >
      {/* Staging: a left rail with work, one quiet top strip when empty. */}
      <aside className="worker-slots-staging" aria-label="Staging held and queued tasks">
        <header className="worker-slots-rail-head">
          <span className="worker-slots-rail-title">Staging</span>
          <span className="worker-slots-rail-sub tabular">
            {heldCount} held · {stagingTasks.length - heldCount} queued
          </span>
        </header>

        {stagingEmpty ? null : (
          <div className="worker-slots-staging-list">
            {stagingTasks.map((task) => {
              const isSelected = selectedTaskId === task.id;
              const isRelated = relatedIds.has(task.id);
              const presentation = selectTaskPresentation(task, presentationContext);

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
                  aria-label={taskCardAriaParts(presentation).join(" — ")}
                  onClick={() => onSelectTask(task.id)}
                >
                  <TaskCardContent presentation={presentation} animated={false} />
                </button>
              );
            })}
          </div>
        )}
      </aside>

      {/* Right lanes: one compact horizontal swimlane per Worker. */}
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
              const occupiedCount = Math.min(
                Math.max(liveTasks.length, worker.activeTasks),
                totalSlots,
              );
              const freeCount = Math.max(0, totalSlots - occupiedCount);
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
                    aria-label={`Inspect Worker ${workerLabel(worker)} — ${occupiedCount}/${totalSlots} running, ${freeCount} free`}
                  >
                    <div className="worker-lane-identity">
                      <span
                        className="connection-dot"
                        data-state={online ? "online" : "offline"}
                        aria-hidden="true"
                      />
                      <span className="worker-lane-name">{workerLabel(worker)}</span>

                    </div>
                    <div className="worker-lane-capacity">
                      <span className="worker-lane-running tabular">
                        {occupiedCount}/{totalSlots} running
                      </span>
                      <span className="worker-lane-free tabular">{freeCount} free</span>
                      <span className="worker-slot-bar" aria-hidden="true">
                        {Array.from({ length: totalSlots }, (_, index) => (
                          <span
                            key={`segment-${worker.workerId}-${index}`}
                            className="worker-slot-segment"
                            data-state={index < occupiedCount ? "busy" : "free"}
                          />
                        ))}
                      </span>
                    </div>
                    <div className="worker-lane-metadata">
                      <span className="worker-lane-host">
                        <span className="worker-lane-field-label">Host</span>
                        <span className="mono">{worker.workerId}</span>
                      </span>
                      {backendLabel ? (
                        <span className="worker-lane-pill">
                          <span className="worker-lane-pill-label">Backend</span>
                          <span>{backendLabel}</span>
                        </span>
                      ) : null}
                      {defaultModel ? (
                        <span className="worker-lane-pill">
                          <span className="worker-lane-pill-label">Model</span>
                          <span className="mono">{defaultModel}</span>
                        </span>
                      ) : null}
                    </div>
                  </button>

                  {liveTasks.length === 0 ? (
                    <div className="worker-lane-idle-line">
                      <span className="worker-lane-idle-dot" aria-hidden="true" />
                      {worker.inventory == null ? "Capacity not reported" : occupiedCount > 0
                        ? "No running tasks in this Space"
                        : `All ${totalSlots} ${totalSlots === 1 ? "slot" : "slots"} idle`}
                    </div>
                  ) : (
                    <div className="worker-lane-slots" data-four-slots={liveTasks.length === 4 || undefined}>
                      {liveTasks.map((task) => {
                        const isSelected = selectedTaskId === task.id;
                        const isRelated = relatedIds.has(task.id);
                        const presentation = selectTaskPresentation(task, presentationContext);
                        const slot = slotLabel(task.slotId);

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
                            aria-label={taskCardAriaParts(presentation, {
                              slotLabel: slot === null ? null : slot,
                            }).join(" — ")}
                            onClick={() => onSelectTask(task.id)}
                          >
                            <TaskCardContent
                              presentation={presentation}
                              inWorkerLane
                              slot={slot}
                              animated={presentation.worker.online !== false}
                            />
                          </button>
                        );
                      })}
                    </div>
                  )}
                </article>
              );
            })}
          </div>
        )}
      </div>
    </section>
  );
}
