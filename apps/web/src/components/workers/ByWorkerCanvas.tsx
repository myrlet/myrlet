import { useWorkspaceStore } from "../../state/useWorkspaceStore";
import { useMemo } from "react";
import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { compareSlotOrder } from "../../model/taskRouting";
import { isClaimedState, isLiveState } from "../../model/taskState";
import { isWorkerOnline, workerLabel } from "../../model/workerPresence";
import { useTaskCardFacts, useTaskPresentation } from "../../state/TaskCardFacts";
import { TaskCard, taskCardAriaParts, slotLabel } from "../TaskCard";
import { harnessName } from "./WorkerInventory";
import { ClusterSlotSummary } from "./WorkerClusterSlots";
import { WorkerLaneHeader } from "./WorkerLaneHeader";
import { sortWorkers } from "./workerFilters";

interface Props {
  tasks: readonly SnapshotTaskSummary[];
  workers: readonly WorkerRecord[];
  relationTasks?: readonly SnapshotTaskSummary[];
  selectedTaskId: string | null;
  onSelectTask: (taskId: string, order: string[]) => void;
}

function LaneTask({ task, selected, onOpen }: { task: SnapshotTaskSummary; selected: boolean; onOpen: () => void }) {
  const presentation = useTaskPresentation(task);
  const { observeCard } = useTaskCardFacts();
  const slot = slotLabel(task.slotId);
  return (
    <div
      ref={isLiveState(task) && task.rounds.knownSteps === 0 && task.executorKind ? undefined : observeCard}
      className="slot-task-card relative flex h-[208px] cursor-pointer overflow-hidden rounded-card bg-card"
      data-task-id={task.id}
      data-status={task.status}
      onClick={onOpen}
    >
      <button
        className="triage-open"
        type="button"
        aria-pressed={selected}
        aria-label={taskCardAriaParts(presentation, { slotLabel: slot }).join(" — ")}
      />
      <TaskCard presentation={presentation} slot={slot} />
    </div>
  );
}

export function ByWorkerCanvas({ tasks, workers, relationTasks, selectedTaskId, onSelectTask }: Props) {
  const onSelectWorker = useWorkspaceStore((s) => s.openWorkersWorkbench);
  const { staging, lanes, order } = useMemo(() => {
    const staging = ["held", "queued", "draft"].flatMap((status) => tasks.filter((task) => task.status === status));
    const active = new Map<string, SnapshotTaskSummary[]>();
    // Idle and closing Tasks still occupy a Slot, so they stay in the Worker's lane.
    for (const task of tasks) {
      if (!isClaimedState(task) || !task.claimedWorkerId) continue;
      const group = active.get(task.claimedWorkerId) ?? [];
      group.push(task);
      active.set(task.claimedWorkerId, group);
    }
    const lanes = sortWorkers(workers).map((worker) => ({
      worker,
      claims: (active.get(worker.workerId) ?? []).sort(compareSlotOrder),
    }));
    const order = [...staging, ...lanes.flatMap((l) => l.claims)].map((t) => t.id);
    return { staging, lanes, order };
  }, [tasks, workers]);
  const card = (task: SnapshotTaskSummary) => (
    <LaneTask
      key={task.id}
      task={task}
      selected={task.id === selectedTaskId}
      onOpen={() => onSelectTask(task.id, order)}
    />
  );
  const counts = ["held", "queued", "draft"]
    .map((status) => {
      const count = staging.filter((t) => t.status === status).length;
      return count || status !== "draft" ? `${count} ${status}` : null;
    })
    .filter(Boolean)
    .join(" · ");
  return (
    <section
      className="worker-slots-view flex h-full min-h-0 w-full flex-col bg-canvas"
      aria-label="By Worker"
      data-staging-empty={!staging.length || undefined}
    >
      <ClusterSlotSummary workers={workers} tasks={relationTasks ?? tasks} />
      <div className="worker-columns flex min-h-0 flex-1 items-start gap-6 overflow-auto">
        <section className="worker-column grid w-[min(320px,calc(100vw-24px))] shrink-0 gap-3" aria-label="Staging">
          <header className="staging-head">
            <strong>Staging</strong>
            <span className="lane-count">{counts}</span>
          </header>
          {staging.map(card)}
          {!staging.length && <p className="lane-empty">No tasks waiting</p>}
        </section>
        {lanes.map(({ worker, claims }) => {
          const slots = worker.inventory?.slots;
          const free = slots == null ? null : Math.max(0, slots - worker.activeTasks);
          const backends = worker.inventory?.executors.map((e) => harnessName(e.kind)).join(" · ");
          return (
            <section
              key={worker.workerId}
              className="worker-column grid w-[min(320px,calc(100vw-24px))] shrink-0 gap-3"
              aria-label={workerLabel(worker)}
            >
              <WorkerLaneHeader worker={worker} onSelect={() => onSelectWorker(worker.workerId)} />
              {claims.map(card)}
              {worker.activeTasks > claims.length && (
                <p className="lane-empty">{worker.activeTasks - claims.length} active outside this view</p>
              )}
              {!isWorkerOnline(worker) ? (
                <p className="lane-empty">Unavailable{slots != null && ` · ${slots} slots last reported`}</p>
              ) : free === null ? (
                <p className="lane-empty">Capacity not reported</p>
              ) : free > 0 ? (
                <p className="lane-empty">
                  {free} free {free === 1 ? "slot" : "slots"}
                  {backends && ` · ${backends} ready`}
                </p>
              ) : null}
            </section>
          );
        })}
        {!workers.length && <p className="lane-empty">No workers enrolled yet.</p>}
      </div>
    </section>
  );
}
