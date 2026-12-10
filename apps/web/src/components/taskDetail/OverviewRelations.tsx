/**
 * Overview inline relations: Parent, Upstream dependencies, Downstream, and
 * Subtasks, resolved against the bounded tree read.
 *
 * Each subsection renders only when it has rows; every row opens its Task
 * through `onSelectTask`, including Tasks outside the loaded workspace that the
 * related read resolved. Nothing here invents a relationship.
 */

import type { TaskRecord, TaskStatus, TaskTreeResponse } from "../../api/types";
import { shortId } from "../../model/shortId";
import { taskDisplayTitle } from "../../model/taskDisplay";
import { TaskStatusBadge } from "../StatusBadge";

/* --------------------------------------------------------------------- */
/* 5. Inline relations                                                    */
/* --------------------------------------------------------------------- */

interface RelationRow {
  readonly id: string;
  readonly title: string;
  readonly status: TaskStatus | null;
}

/**
 * Index the bounded tree read both ways: a parent's children and a Task's
 * dependents. Relations are only those rows; anything the read did not return
 * still lists its real ID so it can be opened through the same callback.
 */
function relationIndex(tree: TaskTreeResponse | null): {
  byId: ReadonlyMap<string, RelationRow>;
  childrenByParent: ReadonlyMap<string, RelationRow[]>;
  dependedOnBy: ReadonlyMap<string, RelationRow[]>;
} {
  const byId = new Map<string, RelationRow>();
  const childrenByParent = new Map<string, RelationRow[]>();
  const dependedOnBy = new Map<string, RelationRow[]>();
  if (tree === null) {
    return { byId, childrenByParent, dependedOnBy };
  }
  const addRow = (row: RelationRow): RelationRow => {
    const existing = byId.get(row.id);
    if (existing !== undefined) {
      return existing;
    }
    byId.set(row.id, row);
    return row;
  };
  for (const entry of tree.related) {
    addRow({ id: entry.id, title: entry.title, status: entry.status });
  }
  for (const entry of tree.tasks) {
    const row = addRow({
      id: entry.id,
      title: entry.task.title,
      status: entry.status,
    });
    if (entry.task.parentTaskId !== null) {
      const siblings = childrenByParent.get(entry.task.parentTaskId) ?? [];
      siblings.push(row);
      childrenByParent.set(entry.task.parentTaskId, siblings);
    }
    for (const dependencyId of entry.task.dependencies) {
      const dependents = dependedOnBy.get(dependencyId) ?? [];
      dependents.push(row);
      dependedOnBy.set(dependencyId, dependents);
    }
  }
  return { byId, childrenByParent, dependedOnBy };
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
                aria-label={`Open ${title.toLowerCase()} Task ${row.id}`}
                title={row.id}
              >
                <span className="dep-card-title truncate">
                  {taskDisplayTitle(row)}
                </span>
                <span className="dep-card-id mono">{shortId(row.id)}</span>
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

export function Relations({
  task,
  tree,
  taskLabels,
  excludeTaskIds,
  onSelectTask,
}: {
  readonly task: TaskRecord;
  readonly tree: TaskTreeResponse | null;
  readonly taskLabels?: ReadonlyMap<string, string>;
  readonly excludeTaskIds?: ReadonlySet<string>;
  readonly onSelectTask?: (taskId: string) => void;
}) {
  const { byId, childrenByParent, dependedOnBy } = relationIndex(tree);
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

  const groups: readonly { title: string; rows: readonly RelationRow[] }[] = [
    { title: "Parent", rows: parentId === null ? [] : [resolve(parentId)] },
    {
      title: "Upstream dependencies",
      rows: task.task.dependencies
        .filter((taskId) => !excludeTaskIds?.has(taskId))
        .map(resolve),
    },
    { title: "Downstream", rows: dependedOnBy.get(task.id) ?? [] },
    {
      title: "Subtasks",
      rows: (childrenByParent.get(task.id) ?? []).filter((row) => row.id !== task.id),
    },
  ];
  const truncated = tree !== null && (tree.truncated || tree.relatedTruncated);
  if (groups.every((group) => group.rows.length === 0) && !truncated) {
    return (
      <p className="detail-relations-standalone">
        Standalone task · no upstream or downstream dependencies
      </p>
    );
  }

  return (
    <section className="detail-section detail-relations" aria-label="Relations">
      <h3 className="detail-section-title">Relations</h3>
      {truncated ? (
        <p className="detail-empty relation-truncated" role="status">
          The Hub returned a bounded relation set; more related Tasks may exist.
        </p>
      ) : null}
      {groups.map((group) => (
        <RelationGroup
          key={group.title}
          title={group.title}
          rows={group.rows}
          currentId={task.id}
          onSelectTask={onSelectTask}
        />
      ))}
    </section>
  );
}
