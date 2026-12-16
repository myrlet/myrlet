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

import type { DependencyCondition, SnapshotTaskSummary, TaskRecord, TaskState, TaskTreeResponse } from "../../api/types";
import { DEPENDENCY_LABELS, taskStateMeta } from "../../format";
import { taskDisplayTitle } from "../../model/taskDisplay";
import { buildTaskRelationIndex } from "../../model/taskRelations";
import type { TaskGraphRow, TaskRelationIndex } from "../../model/taskRelations";
import { taskStateOf } from "../../model/taskState";
import { TaskStatusBadge } from "../StatusBadge";
import { DetailSection } from "./DetailSection";

/* --------------------------------------------------------------------- */
/* 5. Inline relations                                                    */
/* --------------------------------------------------------------------- */

interface RelationRow {
  readonly condition?: DependencyCondition;
  readonly id: string;
  readonly title: string;
  /** The served pair; `null` when no read returned the related Task. */
  readonly state: TaskState | null;
}

function relationRow(row: TaskGraphRow): RelationRow {
  return { id: row.id, title: row.title, state: taskStateOf(row) };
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
  const tasks = new Map<string, TaskRecord | SnapshotTaskSummary>(
    (tree?.tasks ?? []).map((record) => [record.id, record]),
  );
  for (const summary of snapshotTasks) tasks.set(summary.id, summary);
  return buildTaskRelationIndex([...tasks.values()], tree?.related);
}

function RelationGroup({
  title,
  rows,
  onSelectTask,
}: {
  readonly title: string;
  readonly rows: readonly RelationRow[];
  readonly onSelectTask?: (taskId: string) => void;
}) {
  if (rows.length === 0) {
    return null;
  }
  return (
    <div className="detail-relation-group">
      <h4 className="detail-relation-title">
        {title}{rows.length > 1 && ` (${rows.length})`}
      </h4>
      <ul className="dep-list">
        {rows.map((row) => (
          <li key={row.id}>
            <button
              type="button"
              className="dep-card"
              data-relation-id={row.id}
              onClick={() => onSelectTask?.(row.id)}
              disabled={onSelectTask === undefined}
              aria-label={`Open ${title.toLowerCase()} Task ${taskDisplayTitle(row)} · ${row.id}${
                row.state === null ? "" : ` (${taskStateMeta(row.state).label})`
              }`}
              aria-description={row.condition && `Dependency · ${DEPENDENCY_LABELS[row.condition]}`}
              title={`${taskDisplayTitle(row)} · ${row.id}`}
            >
              <span className="dep-card-title">{taskDisplayTitle(row)}</span>
              {row.state === null ? <span className="cell-empty">—</span> : <TaskStatusBadge state={row.state} />}
              {(row.title.trim() || row.condition) && <span className="dep-card-id">
                {row.title.trim() && <span className="mono">#{row.id.slice(-6)}</span>}
                {row.condition && <span>{row.title.trim() && " · "}{DEPENDENCY_LABELS[row.condition]}</span>}
              </span>}
            </button>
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
  blockersShown = false,
  snapshotTasks = [],
  snapshotTruncated = false,
  loading = false,
  error = null,
  taskLabels,
  onSelectTask,
}: {
  readonly task: TaskRecord;
  readonly tree: TaskTreeResponse | null;
  /** BlockerDiagnostic already provides these dependencies as task links. */
  readonly blockersShown?: boolean;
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
      return relationRow(fromTree);
    }
    // Dependencies only ever name executions.
    const blocked = blockedStatusById.get(id);
    return {
      id,
      title: taskLabels?.get(id) ?? "",
      state: blocked === undefined ? null : { kind: "execution", status: blocked },
    };
  };

  const displayedBlockers = new Set(blockersShown
    ? task.blockedBy.map(dep => dep.taskId) : []);
  const upstream = [...task.task.dependencies, ...task.blockedBy]
    .filter(dep => !displayedBlockers.has(dep.taskId))
    .map(dep => ({ ...resolve(dep.taskId), condition: dep.condition }));
  const groups: readonly { title: string; rows: readonly RelationRow[] }[] = [
    { title: "Parent", rows: parentId === null ? [] : [resolve(parentId)] },
    {
      title: displayedBlockers.size ? "Other upstream" : "Upstream",
      rows: uniqueRows(upstream, task.id),
    },
    {
      title: "Downstream",
      rows: uniqueRows((dependedOnBy.get(task.id) ?? []).map(row => ({ ...relationRow(row), condition: row.condition })), task.id),
    },
    {
      title: "Subtasks",
      rows: uniqueRows((childrenByParent.get(task.id) ?? []).map(relationRow), task.id),
    },
  ];
  const truncated = tree !== null && (tree.truncated || tree.relatedTruncated);
  const relationReadPending = loading && tree === null;
  const relationReadFailed = error !== null && tree === null;

  const notice = (
    <>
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
    </>
  );
  const present = groups.filter((group) => group.rows.length > 0);
  if (!present.length) return notice;

  return (
    <DetailSection title="Relations" className="detail-relations">
      {notice}
      {present.map((group) => (
        <RelationGroup
          key={group.title}
          title={group.title}
          rows={group.rows}
          onSelectTask={onSelectTask}
        />
      ))}
    </DetailSection>
  );
}
