import "./lanes.css";
import { useEffect, useMemo, useRef, useState } from "react";
import { ChevronDown, ChevronRight, Plus } from "lucide-react";
import { Button } from "../../shared/ui/Button";
import { useWorkspaceStore } from "../../state/useWorkspaceStore";
import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { compareSlotOrder } from "../../model/taskRouting";
import { cardRelationState, dependencyPeersOf } from "../../model/taskDependencyHighlight";
import { holdsClaim } from "../../model/taskState";
import { useTaskCardFacts, useTaskPresentation } from "../../state/TaskCardFacts";
import { TaskCardStatus } from "../StatusBadge";
import { formatCompactDateTime, slotLabel } from "../../format";
import { taskCardAriaParts } from "../TaskCard";
import { SlotTimeline } from "./SlotTimeline";
import { sortWorkers } from "./workerFilters";

interface Props {
  tasks: readonly SnapshotTaskSummary[];
  workers: readonly WorkerRecord[];
  relationTasks?: readonly SnapshotTaskSummary[];
  selectedTaskId: string | null;
  onSelectTask: (taskId: string, order: string[]) => void;
}

function StagingTaskRow({
  task,
  selected,
  relation,
  onHover,
  onOpen,
}: {
  task: SnapshotTaskSummary;
  selected: boolean;
  relation: "self" | "upstream" | "downstream" | "dimmed" | undefined;
  onHover: (id: string | null) => void;
  onOpen: () => void;
}) {
  const presentation = useTaskPresentation(task);
  const { observeCard } = useTaskCardFacts();
  const slot = slotLabel(task.slotId);
  const reason = task.status === "draft"
    ? "Manual trigger"
    : presentation.signal.text || (task.status === "held" ? "Blocked" : "Queued");
  return (
    <div
      ref={observeCard}
      className="staging-row"
      data-task-id={task.id}
      data-status={task.status}
      data-relation={relation}
      onMouseEnter={() => onHover(task.id)}
      onMouseLeave={() => onHover(null)}
    >
      <button
        className="staging-row-btn"
        type="button"
        aria-pressed={selected}
        aria-label={taskCardAriaParts(presentation, { slotLabel: slot }).join(" — ")}
        onFocus={() => onHover(task.id)}
        onBlur={() => onHover(null)}
        onClick={onOpen}
      >
        <TaskCardStatus state={task.status} />
        <span className="dock-identity truncate" aria-hidden="true">
          {task.handle ? `@${task.handle}` : `#${task.id.slice(-6)}`}
        </span>
        <span className="slot-title truncate" title={task.title}>{task.title || task.id}</span>
        <span className="staging-row-reason truncate" title={presentation.signal.ariaText || reason}>{reason}</span>
        <time className="dock-updated tabular" dateTime={new Date(task.updatedAtMs).toISOString()}>
          {formatCompactDateTime(task.updatedAtMs)}
        </time>
      </button>
    </div>
  );
}

export function ByWorkerCanvas({ tasks, workers, relationTasks, selectedTaskId, onSelectTask }: Props) {
  const sections = useRef<HTMLDivElement>(null);
  const [stagingOpen, setStagingOpen] = useState(false);
  const [hoveredId, setHoveredId] = useState<string | null>(null);
  const peers = useMemo(() => dependencyPeersOf(hoveredId ?? selectedTaskId, relationTasks ?? tasks), [hoveredId, selectedTaskId, relationTasks, tasks]);
  const { waiting, drafts, staging, lanes, order } = useMemo(() => {
    const waiting = ["held", "queued"].flatMap((status) => tasks.filter((task) => task.status === status));
    const drafts = tasks.filter((task) => task.status === "draft");
    const staging = [...waiting, ...drafts];
    const active = new Map<string, SnapshotTaskSummary[]>();
    // Idle and closing Tasks still occupy a Slot, so they stay in the Worker's section.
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
    return { waiting, drafts, staging, lanes, order };
  }, [tasks, workers]);

  useEffect(() => {
    if (!selectedTaskId) return;
    if (staging.some(t => t.id === selectedTaskId) && !stagingOpen) return setStagingOpen(true);
    const card = sections.current?.querySelector<HTMLElement>('.staging-row-btn[aria-pressed="true"], .slot-open[aria-pressed="true"]');
    card?.scrollIntoView?.({ inline: "nearest", block: "nearest" });
  }, [selectedTaskId, staging, stagingOpen]);

  const row = (task: SnapshotTaskSummary) => (
    <StagingTaskRow
      key={task.id}
      task={task}
      selected={task.id === selectedTaskId}
      relation={cardRelationState(task.id, hoveredId ?? selectedTaskId, peers)}
      onHover={setHoveredId}
      onOpen={() => onSelectTask(task.id, order)}
    />
  );

  const counts = [
    waiting.length > 0 ? `${waiting.length} waiting` : null,
    drafts.length > 0 ? `${drafts.length} draft` : null,
  ]
    .filter(Boolean)
    .join(" · ");

  return (
    <section
      className="worker-slots-view"
      aria-label="By Worker"
      data-staging-empty={!staging.length || undefined}
    >
      <div ref={sections} className="worker-sections">
        <div className="worker-sections-inner">
          {staging.length > 0 && (
            <section
              className="worker-staging-bar"
              aria-label="Staging"
              data-open={stagingOpen || undefined}
              tabIndex={-1}
            >
              <button
                type="button"
                className="worker-staging-toggle"
                aria-expanded={stagingOpen}
                onClick={() => setStagingOpen((open) => !open)}
              >
                <span className="worker-staging-title">
                  {stagingOpen ? <ChevronDown size={15} aria-hidden /> : <ChevronRight size={15} aria-hidden />}
                  <strong>Staging</strong>
                  <span className="lane-count tabular">{counts}</span>
                </span>
                <span className="worker-staging-hint">
                  {stagingOpen ? "Hide waiting tasks" : "Show waiting tasks"}
                </span>
              </button>
              <div className="worker-staging-collapse" data-open={stagingOpen || undefined}>
                <div className="worker-staging-collapse-inner">
                  {stagingOpen && (
                    <div className="worker-staging-list">
                      {waiting.map(row)}
                      {drafts.length > 0 && waiting.length > 0 && (
                        <div className="worker-staging-divider">Drafts ({drafts.length})</div>
                      )}
                      {drafts.map(row)}
                    </div>
                  )}
                </div>
              </div>
            </section>
          )}

          {workers.length > 0 && <SlotTimeline tasks={tasks} groups={lanes} selectedTaskId={selectedTaskId}
            onOpen={(id, history) => onSelectTask(id, history ?? (order.includes(id) ? order : [id]))}
            onHover={setHoveredId}
            onToggleWaiting={staging.length > 0 ? () => setStagingOpen((open) => !open) : undefined}
            relation={id => cardRelationState(id, hoveredId ?? selectedTaskId, peers)} />}
          {!workers.length && (
            <div className="worker-fleet-empty flex flex-col items-center gap-3">
              <p className="m-0">No workers enrolled yet.</p>
              <Button size="sm" variant="primary" onClick={() => useWorkspaceStore.getState().openWorkersWorkbench()}>
                <Plus size={14} aria-hidden="true" />
                Pair worker
              </Button>
            </div>
          )}
        </div>
      </div>
    </section>
  );
}
