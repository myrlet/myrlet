/**
 * Narrow-stage Topology list.
 *
 * A stage too narrow for the spatial canvas (phones and split panes below
 * `NARROW_STAGE_WIDTH`) renders the same loaded Tasks as a compact, scrollable
 * list instead of shrinking the board to an unreadable sliver. Every row keeps
 * the card's selection and keyboard contract, and offers the relation entry the
 * canvas provides: it emphasizes the Task's directly connected rows in place.
 */

import { GitFork } from "lucide-react";
import { memo, useEffect, useMemo, useRef, useState } from "react";

import type { SnapshotTaskSummary } from "../../api/types";
import { taskCardAriaParts } from "../TaskCard";
import {
  buildTaskRelationIndex,
  relatedTaskIds,
} from "../../model/taskRelations";
import { selectTaskPresentation } from "../../model/taskPresentation";
import { useTaskCardFacts } from "../../state/TaskCardFacts";
import { TaskStatusBadge } from "../StatusBadge";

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
  readonly onToggleRelations: (taskId: string) => void;
}) {
  const context = useTaskCardFacts();
  const presentation = selectTaskPresentation(task, context);
  const { title, worker, relativeTime, routingPending } = presentation;

  return (
    <li
      ref={task.claimedWorkerId ? undefined : context.observeCard}
      className="atlas-compact-row"
      data-task-id={task.id}
      data-status={task.status}
      data-kind={task.kind}
      data-selected={selected}
      data-relation-focus={relationFocus}
      data-related={related && !selected ? "true" : undefined}
      data-filtered={filteredOut ? "out" : undefined}
    >
      <button
        type="button"
        className="atlas-compact-select"
        disabled={filteredOut}
        aria-pressed={selected}
        aria-label={taskCardAriaParts(presentation).join(" — ")}
        onClick={() => onSelectTask(task.id)}
      >
        <TaskStatusBadge state={task} variant="icon" />
        <span className="atlas-compact-title" title={title}>
          {title}
        </span>
        <span className="atlas-compact-signal" title={presentation.signal.ariaText}>
          {presentation.signal.text}
        </span>
        <span className="atlas-compact-meta tabular">
          {!routingPending && <span className="truncate">{worker.kind === "preferred" ? `Pref ${worker.label}` : worker.label}</span>}
          <span>{relativeTime}</span>
        </span>
      </button>
      {relatedCount > 0 && <button
        type="button"
        disabled={filteredOut}
        className="atlas-compact-relations"
        data-active={relationFocus ? "true" : undefined}
        aria-pressed={relationFocus}
        aria-label={`Show related Tasks for ${title}`}
        title="Show related Tasks"
        onClick={() => onToggleRelations(task.id)}
      >
        <GitFork size={13} strokeWidth={1.75} aria-hidden="true" />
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
  const index = useMemo(() => buildTaskRelationIndex(tasks), [tasks]);
  const focusedRelations = useMemo(
    () => relatedTaskIds(index, relationsFor),
    [index, relationsFor],
  );

  /* Selecting a Task moves the emphasis to its own one-hop relations, so the
     compact list keeps the canvas's selection semantics. */
  useEffect(() => {
    setRelationsFor(null);
  }, [selectedTaskId]);

  /* Reveal the first connected row after the entry, without moving selection. */
  useEffect(() => {
    if (relationsFor === null) return;
    const row = rootRef.current?.querySelector<HTMLElement>(
      '.atlas-compact-row[data-related="true"][data-relation-focus="false"]',
    );
    row?.scrollIntoView?.({ block: "nearest" });
  }, [relationsFor]);

  return (
    <div ref={rootRef} className="atlas-compact-list">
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
            onToggleRelations={(taskId) =>
              setRelationsFor((current) => (current === taskId ? null : taskId))
            }
          />
        ))}
      </ul>
    </div>
  );
});
