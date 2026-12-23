/**
 * Narrow-stage Topology list.
 *
 * A stage too narrow for the spatial canvas (phones and split panes below
 * `NARROW_STAGE_WIDTH`) renders the same loaded Tasks as a compact, scrollable
 * list instead of shrinking the board to an unreadable sliver. Every row keeps
 * the card's selection and keyboard contract, and offers the relation entry the
 * canvas provides: it emphasizes the Task's directly connected rows in place.
 */

import { WorkerMark } from "../workers/WorkerMark";
import { GitFork, X } from "lucide-react";
import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { hiddenPendingBlockerAria, hiddenPendingBlockerCount, mixedPreview } from "./blockerSample";

import { DEPENDENCY_LABELS, slotLabel, taskStateMeta } from "../../format";
import type { SnapshotTaskSummary } from "../../api/types";
import { CardRuntime, CardPlan, PriorityMark, taskCardAriaParts } from "../TaskCard";
import {
  buildTaskRelationIndex,
  relatedTaskIds,
} from "../../model/taskRelations";
import { selectTaskPresentation } from "../../model/taskPresentation";
import { CardUsage } from "../taskDetail/TokenUsage";
import { CardPullRequests } from "../CardOutputs";
import { useDispatchFacts } from "../../state/DispatchContext";
import { minutes, silence } from "../../model/dispatch";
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
  const { estimates, observations, inspect, pulses } = useDispatchFacts();
  const forecast = estimates.get(task.id);
  const activity = task.workerOnline && task.status === "running"
    ? silence(observations.get(task.id), nowMs) : undefined;
  const presentation = mixedPreview(selectTaskPresentation(task, context), 2, context.inboxSummaryByTask);
  const { title, worker, relativeTime, routingPending, stateFacts } = presentation;
  const running = task.status === "running";
  const pending = context.inboxSummaryByTask.get(task.id)?.pendingDecisionCount;
  const hiddenPending = task.status === "held" && presentation.blockers.length > 2
    ? hiddenPendingBlockerCount(presentation.blockers, 2, context.inboxSummaryByTask)
    : 0;
  const finished = task.kind === "execution" && task.status === "finished";
  const facts = context.factsById.get(task.id);
  const failed = facts?.failed && facts.updatedAtMs >= task.updatedAtMs;
  const slot = stateFacts ? slotLabel(worker.slotId) : null;

  return (
    <li
      ref={task.kind === "execution" ? context.observeCard : undefined}
      className="atlas-compact-row"
      data-task-id={task.id}
      data-status={task.status}
      data-kind={task.kind}
      data-selected={selected}
      data-failed={failed || undefined}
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
        {failed ? <strong className="task-card-status">Failed</strong>
          : <TaskCardStatus state={task} stale={presentation.signal.tone === "stale"} />}
        <span className="atlas-compact-title" title={title}>
          <PriorityMark priority={presentation.priority} />{title}
        </span>
        {!finished && <>
          {task.status === "held" && presentation.blockers.length ? (
            <span className="compact-blockers">
              {presentation.blockers.slice(0, 2).map(blocker => <span key={blocker.id}>
                <span className="truncate">{blocker.title}</span>
                <span>{DEPENDENCY_LABELS[blocker.condition]} · {taskStateMeta(blocker).label}</span>
              </span>)}
              {presentation.blockers.length > 2 && `Showing 2 of ${presentation.blockers.length} blockers${hiddenPending > 0 ? ` · ${hiddenPendingBlockerAria(hiddenPending)}` : ""}`}
            </span>
          ) : running ? presentation.currentStep && (
            <span className="atlas-compact-signal truncate" title={presentation.currentStep}>{presentation.currentStep}</span>
          ) : stateFacts ? <CardPlan model={presentation} slotShown={!!slot} /> : (
            <span className="atlas-compact-signal" title={presentation.signal.ariaText}>
              {presentation.signal.text}
              {presentation.blockers.length === 1 && ` · Requires ${DEPENDENCY_LABELS[presentation.blockers[0].condition].toLowerCase()}`}
              {forecast?.unlock ? ` · ~${minutes(forecast.unlock)}` : null}
            </span>
          )}
          <span className="atlas-compact-meta tabular">
            <CardRuntime model={presentation} />
            {worker.kind === "assigned" && worker.workerId && <WorkerMark id={worker.workerId} label={worker.label} osFamily={worker.osFamily} />}
            {!routingPending && <span className="truncate">
              {worker.kind === "preferred" && !presentation.executorPreferred ? `Pref ${worker.label}` : worker.label}
            </span>}
            {slot && <span className="atlas-compact-slot">{slot}</span>}
            {!running && <CardUsage usage={presentation.usage} activeMs={task.rounds.activeMs} compact />}
            {!activity && <span className="atlas-compact-updated">{relativeTime}</span>}
          </span>
        </>}
      </button>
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
      {task.kind === "execution" && <div className="compact-references">
        <span className={presentation.handle ? "triage-handle" : "text-muted"}>{presentation.handle ? `@${presentation.handle}` : `#${task.id.slice(-6)}`}</span>
        {!filteredOut && task.sourceTaskId && inspect && <button type="button" className="retry-link" onClick={() => inspect(task.sourceTaskId!)}>Retry of #{task.sourceTaskId.slice(-6)}</button>}
        {!filteredOut && <CardPullRequests links={presentation.links} limit={2} />}
        {!!pending && context.onOpenInboxForTask && !filteredOut && <button type="button" className="slot-decision"
          onClick={() => context.onOpenInboxForTask?.(task.id)}>{pending === 1 ? "Decision" : `${pending} decisions`}</button>}
        {!running && !!forecast?.impact && <span className="unlock-weight">Unlocks {forecast.impact}</span>}
        {finished && <span className="atlas-compact-updated tabular">{relativeTime}</span>}
        {activity && <span className="activity-age" data-tone={activity.tone} title={activity.text}>{activity.tone} {activity.elapsed}</span>}
      </div>}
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
