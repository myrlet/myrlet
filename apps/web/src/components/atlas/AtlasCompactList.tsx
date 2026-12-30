/** Optional scrollable reading mode. Rows share selection and keyboard
 * navigation with the canvas and can highlight direct relations in place. */

import { GitFork, X } from "lucide-react";
import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { mixedPreview } from "./blockerSample";

import { DEPENDENCY_LABELS, formatRoundStepCounts, slotLabel, taskStateMeta } from "../../format";
import type { SnapshotTaskSummary } from "../../api/types";
import { PriorityMark, taskCardAriaParts } from "../TaskCard";
import {
  buildTaskRelationIndex,
  relatedTaskIds,
} from "../../model/taskRelations";
import { selectTaskPresentation, type TaskPresentation } from "../../model/taskPresentation";
import { taskSalience } from "../../model/taskSalience";
import { useDispatchFacts } from "../../state/DispatchContext";
import { silence } from "../../model/dispatch";
import { dependencyPeersOf } from "../../model/taskDependencyHighlight";
import { useTaskCardFacts } from "../../state/TaskCardFacts";
import { useTaskClock } from "../../state/TaskClockContext";
import { TaskCardStatus } from "../StatusBadge";

export interface AtlasCompactListProps {
  readonly tasks: readonly SnapshotTaskSummary[];
  readonly selectedTaskId: string | null;
  /** Cards muted by an active filter; they stay listed but cannot be selected. */
  readonly filteredOutIds: ReadonlySet<string> | null;
  /** Tasks directly related to the selection, highlighted like the canvas. */
  readonly relationTaskIds: ReadonlySet<string>;
  readonly onSelectTask: (taskId: string) => void;
}

// Keep only the most useful next fact. The workbench owns the full plan and routing.
function compactSignal(task: SnapshotTaskSummary, presentation: TaskPresentation) {
  const { status, signal, currentStep, blockers, relativeTime, roundNumber } = presentation;
  if (status === "held" && blockers.length) {
    if (blockers.length === 1) {
      const [first] = blockers;
      return `${taskStateMeta(first.status).label} · Requires ${DEPENDENCY_LABELS[first.condition]} · ${first.title}`;
    }
    const states = new Set(blockers.slice(0, 2).map(row => taskStateMeta(row.status).label));
    return `${signal.text} · ${[...states].join(" / ")}`;
  }
  if (signal.tone === "stale") return task.workerOnline === false ? "Worker offline" : "Control unavailable";
  if (status === "running") {
    if (currentStep) return currentStep;
    const steps = formatRoundStepCounts(task.rounds);
    return steps === "—" ? "No steps reported" : `${steps} steps`;
  }
  if (status === "idle" || status === "closing") return roundNumber ? `Round ${roundNumber}` : relativeTime;
  if (status === "finished" || status === "failed") return relativeTime;
  return signal.text || relativeTime;
}

function CompactRow({
  task,
  selected,
  filteredOut,
  related,
  relationFocus,
  relatedCount,
  onSelectTask,
  onToggleRelations,
}: {
  readonly task: SnapshotTaskSummary;
  readonly selected: boolean;
  readonly filteredOut: boolean;
  readonly related: boolean;
  readonly relationFocus: boolean;
  readonly relatedCount: number;
  readonly onSelectTask: (taskId: string) => void;
  readonly onToggleRelations: (taskId: string, trigger: HTMLButtonElement) => void;
}) {
  const context = useTaskCardFacts();
  const nowMs = useTaskClock();
  const { observations, pulses } = useDispatchFacts();
  const activity = task.workerOnline && task.status === "running"
    ? silence(observations.get(task.id), nowMs) : undefined;
  const presentation = mixedPreview(selectTaskPresentation(task, context), 2, context.inboxSummaryByTask);
  const { title, worker, stateFacts } = presentation;
  const pending = context.inboxSummaryByTask.get(task.id)?.pendingDecisionCount;
  const openDecision = !filteredOut && !!pending && context.onOpenInboxForTask;
  const facts = context.factsById.get(task.id);
  const failed = facts?.failed && facts.updatedAtMs >= task.updatedAtMs;
  const detail = activity && activity.tone !== "active" ? activity.text : compactSignal(task, presentation);
  const signal = failed ? `Failed run · ${detail}` : detail;
  const slot = stateFacts ? slotLabel(worker.slotId) : null;

  return (
    <li
      ref={context.observeCard}
      className="atlas-compact-row"
      data-task-id={task.id}
      data-status={task.status}
      data-salience={taskSalience(task.status)}
      data-selected={selected}
      data-arrival={pulses.has(task.id) || undefined}
      data-relation-focus={relationFocus}
      data-related={related && !selected ? "true" : undefined}
      data-filtered={filteredOut ? "out" : undefined}
    >
      <button
        type="button"
        className="atlas-compact-select"
        disabled={filteredOut}
        aria-pressed={selected}
        aria-label={[...taskCardAriaParts(presentation, { slotLabel: slot }), failed && "Failed run"].filter(Boolean).join(" — ")}
        onClick={() => onSelectTask(task.id)}
      >
        <TaskCardStatus state={task.status} stale={presentation.signal.tone === "stale"} />
        <span className="atlas-compact-title truncate" title={title}>
          <PriorityMark priority={presentation.priority} />{title}
        </span>
        {!openDecision && <span className="atlas-compact-signal tabular truncate" title={signal}>{signal}</span>}
      </button>
      {openDecision && <button type="button" className="atlas-compact-decision"
        aria-label={`Open ${pending} pending ${pending === 1 ? "decision" : "decisions"} in Inbox for ${title}`}
        onClick={() => openDecision(task.id)}>
        {pending === 1 ? "Decision" : `${pending} decisions`}
      </button>}
      {relatedCount > 0 && <button
        type="button"
        disabled={filteredOut}
        className="atlas-compact-relations"
        data-active={relationFocus ? "true" : undefined}
        aria-pressed={relationFocus}
        aria-label={`Show related Tasks for ${title}`}
        title={`${relatedCount} related ${relatedCount === 1 ? "task" : "tasks"}`}
        onClick={event => onToggleRelations(task.id, event.currentTarget)}
      >
        <GitFork size={13} strokeWidth={1.75} aria-hidden="true" />
        {relatedCount > 1 && <span className="tabular">{relatedCount}</span>}
      </button>}
    </li>
  );
}

export const AtlasCompactList = memo(function AtlasCompactList({
  tasks,
  selectedTaskId,
  filteredOutIds,
  relationTaskIds,
  onSelectTask,
}: AtlasCompactListProps) {
  const [relationsFor, setRelationsFor] = useState<string | null>(null);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const closeRef = useRef<HTMLButtonElement | null>(null);
  const source = useRef<{ trigger: HTMLButtonElement; top: number } | null>(null);
  const index = useMemo(() => buildTaskRelationIndex(tasks), [tasks]);
  const { prs } = useDispatchFacts();
  const focusedRelations = useMemo(() => {
    const ids = new Set(relatedTaskIds(index, relationsFor));
    if (!relationsFor) return ids;
    const peers = dependencyPeersOf(relationsFor, tasks);
    for (const peer of [...peers.upstream, ...peers.downstream]) ids.add(peer);
    const keys = prs.get(relationsFor);
    if (keys?.length) for (const [id, links] of prs) if (links.some(link => keys.includes(link))) ids.add(id);
    return ids;
  }, [index, relationsFor, tasks, prs]);

  useEffect(() => {
    if (!selectedTaskId) return;
    // The newly opened card now owns the return focus, even when the
    // original relationship toggle was several screens away.
    source.current = null;
    setRelationsFor(null);
  }, [selectedTaskId]);

  const origin = relationsFor ? index.byId.get(relationsFor) : null;
  const count = [...focusedRelations].filter(id => id !== relationsFor && index.byId.has(id)).length;
  useEffect(() => {
    if (!origin || !count) setRelationsFor(null);
  }, [origin, count]);

  function toggleRelations(id: string, trigger: HTMLButtonElement) {
    if (id === relationsFor) return setRelationsFor(null);
    const port = rootRef.current?.closest(".atlas-stage-compact");
    source.current = { trigger, top: port?.scrollTop ?? 0 };
    setRelationsFor(id);
  }

  useLayoutEffect(() => {
    const root = rootRef.current;
    if (!root) return;
    if (relationsFor === null) {
      const prior = source.current;
      source.current = null;
      const port = root.closest(".atlas-stage-compact");
      if (prior && port) port.scrollTop = prior.top;
      if (prior?.trigger.isConnected) prior.trigger.focus({ preventScroll: true });
      return;
    }
    closeRef.current?.focus({ preventScroll: true });
    const row = root.querySelector<HTMLElement>(
      '.atlas-compact-row[data-related="true"][data-relation-focus="false"]',
    );
    row?.scrollIntoView?.({ block: "nearest" });
  }, [relationsFor]);

  return (
    <div ref={rootRef} className="atlas-compact-list" onKeyDown={event => {
      if (!relationsFor || event.key !== "Escape") return;
      event.stopPropagation();
      event.preventDefault();
      setRelationsFor(null);
    }}>
      {origin && count > 0 && (
        <button ref={closeRef} className="compact-relation-return" type="button" onClick={() => setRelationsFor(null)}
          aria-label={`Close related tasks and return to ${origin.title}`}>
          <GitFork size={14} aria-hidden />
          <span className="truncate">{origin.title}</span>
          <span className="tabular">{count} related</span>
          <X size={14} aria-hidden />
        </button>
      )}
      <ul className="atlas-compact-rows" role="list" aria-label="Tasks">
        {tasks.map((task) => (
          <CompactRow
            key={task.id}
            task={task}
            selected={task.id === selectedTaskId}
            filteredOut={filteredOutIds !== null && filteredOutIds.has(task.id)}
            relatedCount={[...relatedTaskIds(index, task.id)].filter(id => id !== task.id && index.byId.has(id)).length}
            related={relationsFor ? focusedRelations.has(task.id) : relationTaskIds.has(task.id)}
            relationFocus={relationsFor === task.id}
            onSelectTask={onSelectTask}
            onToggleRelations={toggleRelations}
          />
        ))}
      </ul>
    </div>
  );
});
