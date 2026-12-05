/**
 * Keyboard-reachable Task tree outline for the current workspace (List mode).
 *
 * The List is the dense, scannable workspace: one sticky column header, one
 * direct hierarchy of Task rows, and aligned columns where the Task title is the
 * primary fact and status, latest Progress, and assigned Worker line up. The
 * outline is read-only: copying a Task ID is a desktop row action; on narrow
 * screens it moves to Task Detail only.
 *
 * This module owns the table chrome (truncation notice, workspace and filter
 * controls, empty states, column headers). Row presentation lives in
 * `taskTree/OutlineRow`, and the pure projection in `model/taskTree`.
 */

import { useMemo } from "react";
import { AlertTriangle, ArrowDown, ArrowUp, ChevronsUpDown, PanelRight } from "lucide-react";

import type { WorkerRecord } from "../api/types";
import type { TaskSort, TaskSortKey } from "../model/taskFilters";
import type { TreeRow } from "../model/taskTree";
import type { TaskWorkContext } from "../model/taskContext";
import { OutlineRow } from "./taskTree/OutlineRow";

export interface TaskTreeTableProps {
  readonly rows: readonly TreeRow[];
  readonly workers: readonly WorkerRecord[];
  readonly tasksTruncated: boolean;
  readonly selectedTaskId: string | null;
  readonly allExpanded: boolean;
  /** Derived from `rows` when the caller does not precompute it. */
  readonly hasTreeRows?: boolean;
  readonly inspectorOpen: boolean;
  readonly activeStatusLabel: string | null;
  /** Any narrowing (perspective, status set, query) is active. */
  readonly filterActive?: boolean;
  /** Current List ordering; the header marks the active column with aria-sort. */
  readonly sort?: TaskSort | null;
  readonly onSort?: (key: TaskSortKey) => void;
  /** All Tasks scope: show the WORKSPACE column. */
  readonly showWorkspace?: boolean;
  /** Inspector open: collapse WORKSPACE and UPDATED so the row stays one line. */
  readonly compactColumns?: boolean;
  readonly onSelectTask: (taskId: string) => void;
  readonly onToggleExpand: (taskId: string) => void;
  readonly onToggleExpandAll: () => void;
  readonly onToggleInspector: () => void;
  readonly onCopyId: (taskId: string) => void;
  readonly onClearFilters: () => void;
  /** Phone layout: no per-row copy action; Task Detail keeps copying. */
  readonly compact?: boolean;
  readonly taskContextById?: ReadonlyMap<string, TaskWorkContext>;
  readonly selectedAncestorIds?: ReadonlySet<string>;
  readonly canShowTerminalTasks?: boolean;
  readonly onShowTerminalTasks?: () => void;
  readonly matchedTaskCount?: number;
}

export function TaskTreeTable(props: TaskTreeTableProps) {
  const {
    rows,
    workers,
    tasksTruncated,
    selectedTaskId,
    allExpanded,
    hasTreeRows: hasTreeRowsProp,
    inspectorOpen,
    activeStatusLabel,
    filterActive,
    sort = null,
    onSort,
    showWorkspace = false,
    compactColumns: compactColumnsProp,
    onSelectTask,
    onToggleExpand,
    onToggleExpandAll,
    onToggleInspector,
    onCopyId,
    onClearFilters,
    compact = false,
    taskContextById = new Map(),
    selectedAncestorIds = new Set(),
    canShowTerminalTasks = false,
    onShowTerminalTasks,
    matchedTaskCount,
  } = props;

  const workerById = useMemo(() => {
    const map = new Map<string, WorkerRecord>();
    for (const worker of workers) {
      map.set(worker.workerId, worker);
    }
    return map;
  }, [workers]);

  /* Any row that owns children means the outline shows real hierarchy. */
  const hasTreeRows = hasTreeRowsProp ?? rows.some((row) => row.hasChildren);
  const hasActiveFilter = filterActive ?? activeStatusLabel !== null;
  /* The Inspector already shows workspace and last-write facts, so its open
     state collapses both columns rather than repeating them. */
  const compactColumns = compactColumnsProp ?? inspectorOpen;
  const showWorkspaceColumn = showWorkspace && !compactColumns;
  const showUpdatedColumn = !compactColumns;
  const matchedCount = matchedTaskCount ?? (hasActiveFilter ? rows.filter((row) => row.matchesFilter).length : rows.length);
  const collapsedTaskCount = Math.max(0, matchedCount - rows.length);

  const sortDirection = (key: TaskSortKey): "asc" | "desc" | null =>
    sort !== null && sort.key === key ? sort.direction : null;

  const sortableHeader = (
    key: TaskSortKey,
    label: string,
    className: string,
  ) => {
    const direction = sortDirection(key);
    const sortable = onSort !== undefined;
    return (
      <div
        role="columnheader"
        className={`list-col-label ${className}`}
        aria-sort={
          direction === null
            ? "none"
            : direction === "asc"
              ? "ascending"
              : "descending"
        }
      >
        {sortable ? (
          <button
            type="button"
            className="list-sort-btn"
            data-active={direction !== null}
            onClick={() => onSort(key)}
            title={`Sort by ${label.toLowerCase()}`}
          >
            <span>{label}</span>
            {direction === null ? null : direction === "asc" ? (
              <ArrowUp size={10} aria-hidden="true" />
            ) : (
              <ArrowDown size={10} aria-hidden="true" />
            )}
          </button>
        ) : (
          label
        )}
      </div>
    );
  };

  return (
    <section className="task-pane" aria-label="Task tree in current workspace">
      {tasksTruncated ? (
        <div className="notice-bar">
          <AlertTriangle size={13} aria-hidden="true" />
          <span>Snapshot is bounded; counts reflect loaded Tasks.</span>
        </div>
      ) : null}

      <div className="task-table-scroll list-outline-scroll">
        {/* The filter bar above already shows the active narrowing as pills and
            owns clearing it; the List toolbar keeps only view actions. */}
        <div className="list-inline-controls">
          <div className="list-inline-scope">
            <span className="list-inline-counts tabular">
              {matchedCount}{" "}
              {hasActiveFilter
                ? matchedCount === 1 ? "match" : "matches"
                : matchedCount === 1 ? "Task" : "Tasks"}
              {collapsedTaskCount > 0 && ` · ${collapsedTaskCount} collapsed`}
            </span>
          </div>
          <div className="list-inline-actions">
            {/* Only a tree can expand. A flat scope (or a flat workspace) gets no
                button that would do nothing. */}
            {hasTreeRows ? (
              <button
                type="button"
                className="button button-sm"
                aria-label={allExpanded ? "Collapse all Task trees" : "Expand all Task trees"}
                title={allExpanded ? "Collapse all Task trees" : "Expand all Task trees"}
                onClick={onToggleExpandAll}
              >
                <ChevronsUpDown size={12} aria-hidden="true" />
                <span>{allExpanded ? "Collapse all" : "Expand all"}</span>
              </button>
            ) : null}
            <button
              type="button"
              className="button button-sm"
              data-active={inspectorOpen}
              aria-pressed={inspectorOpen}
              aria-label="Inspector"
              title="Toggle Inspector (I)"
              onClick={onToggleInspector}
            >
              <PanelRight size={12} aria-hidden="true" />
              <span>Inspector</span>
            </button>
          </div>
        </div>

        {rows.length === 0 ? (
          <div className="pane-empty">
            {hasActiveFilter ? (
              <>
                <span className="pane-empty-title">No matching tasks</span>
                <span>No Task matches the current filters.</span>
                <button type="button" className="button button-sm" onClick={onClearFilters}>
                  Clear filters
                </button>
                {canShowTerminalTasks && onShowTerminalTasks !== undefined ? (
                  <button
                    type="button"
                    className="button button-sm button-primary"
                    onClick={onShowTerminalTasks}
                  >
                    Show Finished Tasks in this category
                  </button>
                ) : null}
              </>
            ) : (
              <>
                <span className="pane-empty-title">No Tasks in this workspace</span>
                <span>
                  Choose another workspace, or submit Tasks from the Myrlet CLI or an
                  enrolled agent.
                </span>
              </>
            )}
          </div>
        ) : (
          <div className="list-outline-inner">
            <div
              role="table"
              className="list-outline"
              data-tree={hasTreeRows}
              data-show-workspace={showWorkspaceColumn}
              data-show-updated={showUpdatedColumn}
              aria-label="Tasks in this workspace with hierarchy, status, latest progress, and assigned Worker"
            >
              <div role="row" className="list-columns">
                <div role="columnheader" className="list-col-label">
                  Task
                </div>
                {sortableHeader("status", "Status", "list-col-status")}
                {sortableHeader("progress", "Progress", "list-col-progress")}
                <div role="columnheader" className="list-col-label list-col-worker">
                  Worker
                </div>
                {showWorkspaceColumn ? (
                  <div role="columnheader" className="list-col-label list-col-workspace">
                    Workspace
                  </div>
                ) : null}
                {showUpdatedColumn
                  ? sortableHeader("updated", "Updated", "list-col-updated")
                  : null}
                <div role="columnheader" className="list-col-label list-col-actions">
                  <span className="visually-hidden">Actions</span>
                </div>
              </div>

              <div className="list-tree-rows" role="rowgroup">
                {rows.map((row) => (
                  <OutlineRow
                    key={row.id}
                    row={row}
                    selected={row.id === selectedTaskId}
                    workerById={workerById}
                    onSelectTask={onSelectTask}
                    onToggleExpand={onToggleExpand}
                    onCopyId={onCopyId}
                    compact={compact}
                    taskContext={taskContextById.get(row.id) ?? null}
                    containsSelection={selectedAncestorIds.has(row.id)}
                    showWorkspace={showWorkspaceColumn}
                    showUpdated={showUpdatedColumn}
                  />
                ))}
              </div>
            </div>
          </div>
        )}
      </div>
    </section>
  );
}
