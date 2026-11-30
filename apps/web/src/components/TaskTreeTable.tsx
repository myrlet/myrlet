/**
 * Keyboard-reachable Task tree outline for the current category (List mode).
 *
 * The List is the dense, scannable workspace: one sticky column header, one
 * direct hierarchy of Task rows, and aligned columns where the Task title is the
 * primary fact and status, latest Progress, and assigned Worker line up. The
 * outline is read-only: copying a Task ID is a desktop row action; on narrow
 * screens it moves to Task Detail only.
 *
 * This module owns the table chrome (truncation notice, category and filter
 * controls, empty states, column headers). Row presentation lives in
 * `taskTree/OutlineRow`, and the pure projection in `model/taskTree`.
 */

import { useMemo } from "react";
import { AlertTriangle, ChevronsUpDown, PanelRight, X } from "lucide-react";

import type { WorkerRecord } from "../api/types";
import type { TaskCategorySummary } from "../model/taskCategories";
import type { TreeRow } from "../model/taskTree";
import { CategoryPicker } from "./CategoryPicker";
import { OutlineRow } from "./taskTree/OutlineRow";

export interface TaskTreeTableProps {
  readonly rows: readonly TreeRow[];
  readonly workers: readonly WorkerRecord[];
  readonly categories: readonly TaskCategorySummary[];
  readonly currentCategory: string | null;
  /** Every loaded Task, the honest count for the `All Tasks` scope. */
  readonly totalTaskCount: number;
  readonly onSelectCategory: (category: string) => void;
  readonly tasksTruncated: boolean;
  readonly selectedTaskId: string | null;
  readonly allExpanded: boolean;
  readonly inspectorOpen: boolean;
  readonly activeStatusLabel: string | null;
  readonly onSelectTask: (taskId: string) => void;
  readonly onToggleExpand: (taskId: string) => void;
  readonly onToggleExpandAll: () => void;
  readonly onToggleInspector: () => void;
  readonly onCopyId: (taskId: string) => void;
  readonly hasActiveFilter: boolean;
  readonly onClearFilters: () => void;
  /** Phone layout: no per-row copy action; Task Detail keeps copying. */
  readonly compact: boolean;
}

export function TaskTreeTable(props: TaskTreeTableProps) {
  const {
    rows,
    workers,
    categories,
    currentCategory,
    totalTaskCount,
    onSelectCategory,
    tasksTruncated,
    selectedTaskId,
    allExpanded,
    inspectorOpen,
    activeStatusLabel,
    onSelectTask,
    onToggleExpand,
    onToggleExpandAll,
    onToggleInspector,
    onCopyId,
    hasActiveFilter,
    onClearFilters,
    compact,
  } = props;

  const workerById = useMemo(() => {
    const map = new Map<string, WorkerRecord>();
    for (const worker of workers) {
      map.set(worker.workerId, worker);
    }
    return map;
  }, [workers]);

  /* Any row that owns children means the outline shows real hierarchy. */
  const hasTreeRows = rows.some((row) => row.hasChildren);

  return (
    <section className="task-pane" aria-label="Task tree in current category">
      {tasksTruncated ? (
        <div className="notice-bar">
          <AlertTriangle size={13} aria-hidden="true" />
          <span>Snapshot is bounded; counts reflect loaded Tasks.</span>
        </div>
      ) : null}

      <div className="task-table-scroll list-outline-scroll">
        <div className="list-inline-controls">
          <div className="list-inline-scope">
            <CategoryPicker
              categories={categories}
              currentCategory={currentCategory}
              totalTaskCount={totalTaskCount}
              onSelectCategory={onSelectCategory}
            />
            {activeStatusLabel === null ? null : (
              <span className="active-filter-pill">
                <span>Filtered: {activeStatusLabel}</span>
                <button
                  type="button"
                  className="active-filter-clear"
                  aria-label="Clear status filter"
                  onClick={onClearFilters}
                >
                  <X size={12} aria-hidden="true" />
                </button>
              </span>
            )}
          </div>
          <div className="list-inline-actions">
            {/* Only a tree can expand. A flat scope (or a flat category) gets no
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
              </>
            ) : (
              <>
                <span className="pane-empty-title">No Tasks in this category</span>
                <span>
                  Choose another category, or submit Tasks from the Myrlet CLI or an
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
              aria-label="Tasks in this category with hierarchy, status, latest progress, and assigned Worker"
            >
              <div role="row" className="list-columns">
                <div role="columnheader" className="list-col-label">
                  Task
                </div>
                <div role="columnheader" className="list-col-label">
                  Status
                </div>
                <div role="columnheader" className="list-col-label">
                  Progress
                </div>
                <div role="columnheader" className="list-col-label">
                  Worker
                </div>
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
