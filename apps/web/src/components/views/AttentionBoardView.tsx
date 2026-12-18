/**
 * Attention Board view: 1:1 status/urgency bands with cross-band dependency
 * highlighting on hover or keyboard focus.
 */

import { useMemo, useState } from "react";
import { ChevronDown, ChevronRight } from "lucide-react";

import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { cardRelationState, dependencyPeersOf } from "../../model/taskDependencyHighlight";
import { isTaskTerminal } from "../../model/taskState";
import { useTaskCardFacts, useTaskPresentation } from "../../state/TaskCardFacts";
import { TaskCard } from "../TaskCard";

export interface AttentionBoardViewProps {
  readonly tasks: readonly SnapshotTaskSummary[];
  readonly workers: readonly WorkerRecord[];
  readonly selectedTaskId: string | null;
  readonly onSelectTask: (taskId: string, order: readonly string[]) => void;
}

function BoardCard({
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

export function AttentionBoardView({ tasks, workers, selectedTaskId, onSelectTask }: AttentionBoardViewProps) {
  const { inboxSummaryByTask } = useTaskCardFacts();
  const [hoveredId, setHoveredId] = useState<string | null>(null);
  const [finishedOpen, setFinishedOpen] = useState(false);

  const workerById = useMemo(
    () => new Map(workers.map((w) => [w.workerId, w] as const)),
    [workers],
  );
  const peers = useMemo(() => dependencyPeersOf(hoveredId, tasks), [hoveredId, tasks]);

  const bands = useMemo(() => {
    const running: SnapshotTaskSummary[] = [];
    const waiting: SnapshotTaskSummary[] = [];
    const blocked: SnapshotTaskSummary[] = [];
    const terminal: SnapshotTaskSummary[] = [];

    for (const t of tasks) {
      if (t.kind === "execution" && isTaskTerminal(t)) {
        terminal.push(t);
        continue;
      }
      const summary = inboxSummaryByTask.get(t.id);
      const needsHuman = (summary?.pendingDecisionCount ?? 0) > 0;
      if (t.status === "idle" || needsHuman) {
        waiting.push(t);
      } else if (t.status === "running" || t.status === "starting" || t.status === "closing" || t.status === "active") {
        running.push(t);
      } else {
        blocked.push(t);
      }
    }

    const byUpdated = (a: SnapshotTaskSummary, b: SnapshotTaskSummary) => b.updatedAtMs - a.updatedAtMs;
    running.sort(byUpdated);
    waiting.sort(byUpdated);
    blocked.sort(byUpdated);
    terminal.sort(byUpdated);
    return { running, waiting, blocked, terminal };
  }, [tasks, inboxSummaryByTask]);

  const order = useMemo(
    () => [...bands.running, ...bands.waiting, ...bands.blocked, ...bands.terminal].map((t) => t.id),
    [bands],
  );

  const hasRelationHighlight = peers.upstream.size > 0 || peers.downstream.size > 0;
  const activeBands = [
    { id: "running", title: "Running Now", tone: "running", items: bands.running },
    { id: "waiting", title: "Waiting on You · Idle & Decisions", tone: "idle", items: bands.waiting },
    { id: "blocked", title: "Blocked & Queued", tone: "held", items: bands.blocked },
  ].filter((b) => b.items.length > 0);

  const showFinished = finishedOpen || activeBands.length === 0;

  return (
    <div className="flow-view board-view" aria-label="Task Attention Board">
      <div className="board-hint-bar">
        <span className="flow-legend">
          {hasRelationHighlight ? (
            <>
              Dependency trace:{" "}
              <strong className="relation-legend-up">Upstream ({peers.upstream.size})</strong>
              {" → "}
              <strong>Hovered</strong>
              {" → "}
              <strong className="relation-legend-down">Downstream ({peers.downstream.size})</strong>
            </>
          ) : (
            "Hover or focus any card to highlight its upstream blockers and downstream dependents across bands"
          )}
        </span>
      </div>

      {activeBands.map((band) => (
        <section key={band.id} className="flow-section board-band" data-tone={band.tone}>
          <header className="flow-section-head">
            <div className="flow-section-title-group">
              <span className="board-band-dot" data-tone={band.tone} aria-hidden="true" />
              <h3>{band.title}</h3>
              <span className="hub-pill tabular">{band.items.length}</span>
            </div>
          </header>
          <div className="flow-card-grid">
            {band.items.map((task) => (
              <BoardCard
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
      ))}

      {bands.terminal.length > 0 && (
        <section className="flow-section flow-terminal-section">
          <button
            type="button"
            className="flow-collapse-bar"
            aria-expanded={showFinished}
            onClick={() => setFinishedOpen((v) => !v)}
          >
            {showFinished ? <ChevronDown size={14} aria-hidden="true" /> : <ChevronRight size={14} aria-hidden="true" />}
            <span>Finished &amp; Cancelled</span>
            <span className="hub-pill tabular">{bands.terminal.length}</span>
          </button>
          {showFinished && (
            <div className="flow-card-grid">
              {bands.terminal.map((task) => (
                <BoardCard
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
