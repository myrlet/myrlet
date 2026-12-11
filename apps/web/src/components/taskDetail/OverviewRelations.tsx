/**
 * Overview inline relations: Parent, Upstream dependencies, Downstream, and
 * Subtasks.
 *
 * The tree read is root-scoped: it carries the selected Task's root subtree but
 * not a sibling root that depends on it. Downstream and Subtasks are therefore
 * indexed from the loaded Snapshot's dependency and parent fields as well, and
 * the tree fills in rows the Snapshot page did not carry. A bounded page never
 * reads as "standalone": the notice states what the loaded set could miss.
 *
 * Each subsection renders only when it has rows; every row opens its Task
 * through `onSelectTask`, including Tasks outside the loaded workspace that the
 * related read resolved. Nothing here invents a relationship.
 */

import type {
  SnapshotTaskSummary,
  TaskRecord,
  TaskStatus,
  TaskTreeResponse,
} from "../../api/types";
import { TASK_STATUS_META } from "../../format";
import { shortId } from "../../model/shortId";
import { taskDisplayTitle } from "../../model/taskDisplay";
import { buildTaskRelationIndex } from "../../model/taskPresentation";
import type { TaskRelationIndex } from "../../model/taskPresentation";
import { TaskStatusBadge } from "../StatusBadge";
import { DetailSection } from "./DetailSection";

/* --------------------------------------------------------------------- */
/* 5. Inline relations                                                    */
/* --------------------------------------------------------------------- */

interface RelationRow {
  readonly id: string;
  readonly title: string;
  readonly status: TaskStatus | null;
}

/**
 * Index the bidirectional relation facts once, from the shared model. The tree
 * is root-scoped, so a sibling root that depends on this Task only appears
 * through the Snapshot; the Snapshot page is itself bounded. Rows the reads did
 * not return still list their real ID so they can be opened through the same
 * callback.
 */
function relationIndex(
  tree: TaskTreeResponse | null,
  snapshotTasks: readonly SnapshotTaskSummary[],
): Pick<TaskRelationIndex, "byId" | "childrenByParent" | "dependedOnBy"> {
  const tasks = new Map<string, TaskRecord | SnapshotTaskSummary>((tree?.tasks ?? []).map(record => [record.id, record]));
  for (const summary of snapshotTasks) tasks.set(summary.id, summary);
  return buildTaskRelationIndex([...tasks.values()], tree?.related);
}

function RelationGroup({
  title,
  rows,
  currentId,
  onSelectTask,
}: {
  readonly title: string;
  readonly rows: readonly RelationRow[];
  readonly currentId: string;
  readonly onSelectTask?: (taskId: string) => void;
}) {
  if (rows.length === 0) {
    return null;
  }
  return (
    <div className="detail-relation-group">
      <h4 className="detail-relation-title">{title}</h4>
      <ul className="dep-list">
        {rows.map((row) => (
          <li key={row.id}>
            <div className="dep-card" data-current={row.id === currentId ? "true" : undefined}>
              <button
                type="button"
                className="dep-card-main"
                onClick={() => onSelectTask?.(row.id)}
                disabled={onSelectTask === undefined}
                aria-label={`Open ${title.toLowerCase()} Task ${row.id}${
                  row.status === null ? "" : ` (${TASK_STATUS_META[row.status].label})`
                }`}
                title={row.id}
              >
                <span className="dep-card-title truncate">
                  {taskDisplayTitle(row)}
                </span>
                {row.title.trim() && <span className="dep-card-id mono">{shortId(row.id)}</span>}
              </button>
              {row.status === null ? (
                <span className="cell-empty">—</span>
              ) : (
                <TaskStatusBadge status={row.status} compact />
              )}
            </div>
          </li>
        ))}
      </ul>
    </div>
  );
}

function uniqueRows(rows: readonly RelationRow[], currentId: string): RelationRow[] {
  const seen = new Set<string>([currentId]);
  const out: RelationRow[] = [];
  for (const row of rows) {
    if (seen.has(row.id)) {
      continue;
    }
    seen.add(row.id);
    out.push(row);
  }
  return out;
}

export function Relations({
  task,
  tree,
  snapshotTasks = [],
  snapshotTruncated = false,
  loading = false,
  error = null,
  taskLabels,
  onSelectTask,
}: {
  readonly task: TaskRecord;
  readonly tree: TaskTreeResponse | null;
  /** Loaded Snapshot summaries; the tree read alone is root-scoped. */
  readonly snapshotTasks?: readonly SnapshotTaskSummary[];
  /** The loaded Snapshot page omits older Tasks that may carry a relation. */
  readonly snapshotTruncated?: boolean;
  /** The Task detail or tree read is in flight without a committed result. */
  readonly loading?: boolean;
  /** The last relation read failed; rows may be missing. */
  readonly error?: string | null;
  readonly taskLabels?: ReadonlyMap<string, string>;
  readonly onSelectTask?: (taskId: string) => void;
}) {
  const { byId, childrenByParent, dependedOnBy } = relationIndex(tree, snapshotTasks);
  const blockedStatusById = new Map(task.blockedBy.map((dep) => [dep.taskId, dep.status]));
  const parentId = task.task.parentTaskId;
  const resolve = (id: string): RelationRow => {
    const fromTree = byId.get(id);
    if (fromTree !== undefined) {
      return fromTree.status === null && blockedStatusById.has(id)
        ? { ...fromTree, status: blockedStatusById.get(id) ?? null }
        : fromTree;
    }
    return {
      id,
      title: taskLabels?.get(id) ?? "",
      status: blockedStatusById.get(id) ?? null,
    };
  };

  /* A held Task names its blockers here, once each, with their reported
     status. The status banner only says a prerequisite blocks the Task, so the
     IDs never repeat; other upstream rows stay visible. */
  const heldBlockers: readonly RelationRow[] =
    task.status === "held"
      ? uniqueRows(
          task.blockedBy.map((dep) => ({
            ...resolve(dep.taskId),
            status: dep.status,
          })),
          task.id,
        )
      : [];
  const groups: readonly { title: string; rows: readonly RelationRow[] }[] = [
    { title: "Parent", rows: parentId === null ? [] : [resolve(parentId)] },
    { title: "Blocked by", rows: heldBlockers },
    {
      title: "Upstream dependencies",
      rows: uniqueRows(
        task.task.dependencies
          .filter((id) => task.status !== "held" || !blockedStatusById.has(id))
          .map(resolve),
        task.id,
      ),
    },
    {
      title: "Downstream",
      rows: uniqueRows(dependedOnBy.get(task.id) ?? [], task.id),
    },
    {
      title: "Subtasks",
      rows: uniqueRows(childrenByParent.get(task.id) ?? [], task.id),
    },
  ];
  const truncated = tree !== null && (tree.truncated || tree.relatedTruncated);
  const bounded = truncated || snapshotTruncated;
  const relationReadPending = loading && tree === null;
  const relationReadFailed = error !== null && tree === null;

  if (
    !relationReadPending &&
    !relationReadFailed &&
    !bounded &&
    groups.every((group) => group.rows.length === 0)
  ) {
    return (
      <DetailSection title="Relations" className="detail-relations">
        <p className="detail-relations-standalone">
          Standalone task · no upstream or downstream dependencies
        </p>
      </DetailSection>
    );
  }

  return (
    <DetailSection title="Relations" className="detail-relations">
      {relationReadPending ? (
        <p className="detail-empty relation-truncated" role="status">
          Loading related Tasks…
        </p>
      ) : null}
      {relationReadFailed ? (
        <p className="detail-empty relation-truncated" role="status">
          Related Tasks could not be read; the rows below are from the loaded Snapshot.
        </p>
      ) : null}
      {truncated ? (
        <p className="detail-empty relation-truncated" role="status">
          The Hub returned a bounded relation set; more related Tasks may exist.
        </p>
      ) : null}
      {snapshotTruncated && !truncated ? (
        <p className="detail-empty relation-truncated" role="status">
          The Snapshot page is bounded; an older Task outside it may carry a relation.
        </p>
      ) : null}
      {relationReadPending && groups.every((group) => group.rows.length === 0) ? null : (
        groups
          .filter((group) => group.rows.length > 0)
          .map((group) => (
            <RelationGroup
              key={group.title}
              title={group.title}
              rows={group.rows}
              currentId={task.id}
              onSelectTask={onSelectTask}
            />
          ))
      )}
    </DetailSection>
  );
}
