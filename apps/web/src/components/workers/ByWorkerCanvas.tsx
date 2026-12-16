import { useWorkspaceStore } from "../../state/useWorkspaceStore";
import { useMemo, useRef } from "react";
import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { compareSlotOrder } from "../../model/taskRouting";
import { holdsClaim, isLiveState } from "../../model/taskState";
import { isWorkerSchedulable, workerLabel } from "../../model/workerPresence";
import { useTaskCardFacts, useTaskPresentation } from "../../state/TaskCardFacts";
import { nodeHeightFor } from "../workAtlasLayout";
import { slotLabel } from "../../format";
import { TaskCard, taskCardAriaParts } from "../TaskCard";
import { HarnessGlyph, harnessName } from "./WorkerInventory";
import { ClusterSlotSummary } from "./WorkerClusterSlots";
import { LaneNavigation } from "./LaneNavigation";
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
      ref={observeCard}
      className="slot-task-card relative flex cursor-pointer overflow-hidden rounded-card bg-card"
      style={{ minHeight: nodeHeightFor(task) }}
      data-task-id={task.id}
      data-status={task.status}
      onClick={event => {
        // Text and metrics share the card hit area. Always restore focus to
        // this card after closing a workbench opened from any of them.
        event.currentTarget.querySelector<HTMLElement>(".triage-open")?.focus({ preventScroll: true });
        onOpen();
      }}
    >
      <button
        className="triage-open"
        type="button"
        aria-pressed={selected}
        aria-label={taskCardAriaParts(presentation, { slotLabel: slot }).join(" — ")}
      />
      <TaskCard presentation={presentation} slot={slot} density={isLiveState(task) ? "detail" : "regular"} />
    </div>
  );
}

export function ByWorkerCanvas({ tasks, workers, relationTasks, selectedTaskId, onSelectTask }: Props) {
  const columns = useRef<HTMLDivElement>(null);
  const onSelectWorker = useWorkspaceStore((s) => s.openWorkersWorkbench);
  const { staging, lanes, order } = useMemo(() => {
    const staging = ["held", "queued", "draft"].flatMap((status) => tasks.filter((task) => task.status === status));
    const active = new Map<string, SnapshotTaskSummary[]>();
    // Idle and closing Tasks still occupy a Slot, so they stay in the Worker's lane.
    for (const task of tasks) {
      if (!holdsClaim(task) || !task.claimedWorkerId) continue;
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
      return count ? `${count} ${status}` : null;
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
      <LaneNavigation columns={columns} lanes={lanes} waiting={staging.length} />
      <div ref={columns} className="worker-columns">
        <section className="worker-column grid w-[min(320px,calc(100vw-24px))] shrink-0 gap-3" aria-label="Staging" tabIndex={-1}>
          <header className="staging-head">
            <strong>Staging</strong>
            {counts && <span className="lane-count">{counts}</span>}
          </header>
          {staging.map(card)}
          {!staging.length && <p className="lane-empty">No tasks waiting</p>}
        </section>
        {lanes.map(({ worker, claims }) => {
          const slots = worker.inventory?.slots;
          const free = slots == null ? null : Math.max(0, slots - worker.activeTasks);
          const backends = [...new Set(worker.inventory?.executors.map(e => e.kind))];
          return (
            <section
              key={worker.workerId}
              className="worker-column grid w-[min(320px,calc(100vw-24px))] shrink-0 gap-3"
              tabIndex={-1}
              aria-label={workerLabel(worker)}
            >
              <WorkerLaneHeader worker={worker} claims={claims} onSelect={() => onSelectWorker(worker.workerId)} />
              {claims.map(card)}
              {worker.activeTasks > claims.length && (
                <p className="lane-empty">{worker.activeTasks - claims.length} claims outside this view</p>
              )}
              {!isWorkerSchedulable(worker) ? (
                <p className="lane-empty">Unavailable{slots != null && ` · ${slots} slots last reported`}</p>
              ) : free === null ? (
                <p className="lane-empty">Capacity not reported</p>
              ) : free > 0 ? (
                <p className="lane-empty lane-capacity">
                  <span>{free} free {free === 1 ? "slot" : "slots"}</span>
                  {backends.map(kind => (
                    <span className="worker-harness-pill-icon" key={kind} role="img"
                      title={harnessName(kind)} aria-label={`${harnessName(kind)} ready`}>
                      <HarnessGlyph kind={kind} />
                    </span>
                  ))}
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
