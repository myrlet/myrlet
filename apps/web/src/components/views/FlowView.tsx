/**
 * Flow view: 1:1 Active Dependency Pipelines + Independent Active Grid.
 *
 * Keeps full reading-size TaskCards (zero zoom-out shrinking) while preserving
 * left-to-right dependency causality for connected active chains.
 */

import { useMemo, useState } from "react";
import { ArrowRight, ChevronDown, ChevronRight, GitBranch } from "lucide-react";

import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { cardRelationState, dependencyPeersOf, partitionFlowTasks } from "../../model/taskDependencyHighlight";
import { useTaskCardFacts, useTaskPresentation } from "../../state/TaskCardFacts";
import { TaskCard } from "../TaskCard";

export interface FlowViewProps {
  readonly tasks: readonly SnapshotTaskSummary[];
  readonly workers: readonly WorkerRecord[];
  readonly selectedTaskId: string | null;
  readonly onSelectTask: (taskId: string, order: readonly string[]) => void;
}

function FlowCard({
  task,
  worker,
  selected,
  relation,
  onHover,
  onSelect,
}: {
  readonly task: SnapshotTaskSummary;
  readonly worker?: WorkerRecord;
  readonly selected: boolean;
  readonly relation: "self" | "upstream" | "downstream" | "dimmed" | undefined;
  readonly onHover: (id: string | null) => void;
  readonly onSelect: () => void;
}) {
  const { observeCard } = useTaskCardFacts();
  const presentation = useTaskPresentation(task, worker);
  return (
    <div
      ref={observeCard}
      className="slot-task-card flow-card"
      data-task-id={task.id}
      data-status={task.status}
      data-selected={selected || undefined}
      data-relation={relation}
      onMouseEnter={() => onHover(task.id)}
      onMouseLeave={() => onHover(null)}
    >
      <button
        type="button"
        className="triage-open"
        aria-label={`Open ${presentation.title}`}
        onFocus={() => onHover(task.id)}
        onBlur={() => onHover(null)}
        onClick={onSelect}
      />
      <TaskCard presentation={presentation} density="detail" />
    </div>
  );
}

export function FlowView({ tasks, workers, selectedTaskId, onSelectTask }: FlowViewProps) {
  const [hoveredId, setHoveredId] = useState<string | null>(null);
  const [finishedOpen, setFinishedOpen] = useState(false);

  const workerById = useMemo(
    () => new Map(workers.map((w) => [w.workerId, w] as const)),
    [workers],
  );
  const { pipelines, standalone, terminal } = useMemo(() => partitionFlowTasks(tasks), [tasks]);
  const peers = useMemo(() => dependencyPeersOf(hoveredId, tasks), [hoveredId, tasks]);

  const order = useMemo(() => {
    const ids: string[] = [];
    for (const p of pipelines) {
      for (const stage of p.stages) {
        for (const t of stage) ids.push(t.id);
      }
    }
    for (const t of standalone) ids.push(t.id);
    for (const t of terminal) ids.push(t.id);
    return ids;
  }, [pipelines, standalone, terminal]);

  const showFinished = finishedOpen || (pipelines.length === 0 && standalone.length === 0);

  return (
    <div className="flow-view" aria-label="Task Flow pipelines">
      {pipelines.length > 0 && (
        <section className="flow-section">
          <header className="flow-section-head">
            <div className="flow-section-title-group">
              <GitBranch size={14} aria-hidden="true" />
              <h3>Active Pipelines</h3>
              <span className="hub-pill tabular">{pipelines.length}</span>
            </div>
            <span className="flow-legend">
              Upstream → Downstream · Hover any card to trace dependencies
            </span>
          </header>

          <div className="flow-pipelines">
            {pipelines.map((pipeline, idx) => (
              <div key={pipeline.id} className="flow-pipeline-band">
                <div className="flow-pipeline-meta">
                  <span className="flow-pipeline-label">Chain {idx + 1}</span>
                  <span className="hub-pill tabular">{pipeline.total} tasks · {pipeline.stages.length} stages</span>
                </div>
                <div className="flow-pipeline-track">
                  {pipeline.stages.map((stage, sIdx) => (
                    <div key={sIdx} className="flow-stage-wrap">
                      {sIdx > 0 && (
                        <div className="flow-stage-arrow" aria-hidden="true">
                          <ArrowRight size={16} strokeWidth={1.8} />
                        </div>
                      )}
                      <div className="flow-stage-col">
                        {stage.map((task) => (
                          <FlowCard
                            key={task.id}
                            task={task}
                            worker={task.claimedWorkerId ? workerById.get(task.claimedWorkerId) : undefined}
                            selected={selectedTaskId === task.id}
                            relation={cardRelationState(task.id, hoveredId, peers)}
                            onHover={setHoveredId}
                            onSelect={() => onSelectTask(task.id, order)}
                          />
                        ))}
                      </div>
                    </div>
                  ))}
                </div>
              </div>
            ))}
          </div>
        </section>
      )}

      {standalone.length > 0 && (
        <section className="flow-section">
          <header className="flow-section-head">
            <div className="flow-section-title-group">
              <h3>Independent Active</h3>
              <span className="hub-pill tabular">{standalone.length}</span>
            </div>
          </header>
          <div className="flow-card-grid">
            {standalone.map((task) => (
              <FlowCard
                key={task.id}
                task={task}
                worker={task.claimedWorkerId ? workerById.get(task.claimedWorkerId) : undefined}
                selected={selectedTaskId === task.id}
                relation={cardRelationState(task.id, hoveredId, peers)}
                onHover={setHoveredId}
                onSelect={() => onSelectTask(task.id, order)}
              />
            ))}
          </div>
        </section>
      )}

      {terminal.length > 0 && (
        <section className="flow-section flow-terminal-section">
          <button
            type="button"
            className="flow-collapse-bar"
            aria-expanded={showFinished}
            onClick={() => setFinishedOpen((v) => !v)}
          >
            {showFinished ? <ChevronDown size={14} aria-hidden="true" /> : <ChevronRight size={14} aria-hidden="true" />}
            <span>Finished &amp; Cancelled</span>
            <span className="hub-pill tabular">{terminal.length}</span>
          </button>
          {showFinished && (
            <div className="flow-card-grid">
              {terminal.map((task) => (
                <FlowCard
                  key={task.id}
                  task={task}
                  worker={task.claimedWorkerId ? workerById.get(task.claimedWorkerId) : undefined}
                  selected={selectedTaskId === task.id}
                  relation={cardRelationState(task.id, hoveredId, peers)}
                  onHover={setHoveredId}
                  onSelect={() => onSelectTask(task.id, order)}
                />
              ))}
            </div>
          )}
        </section>
      )}

      {tasks.length === 0 && (
        <div className="hub-empty-hint">No tasks in this scope.</div>
      )}
    </div>
  );
}
