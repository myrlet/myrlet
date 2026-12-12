/**
 * Floating Task List Panel — a lightweight, collapsible outline panel that sits
 * alongside the live Canvas without replacing it. Clicking any Task selects it
 * and smoothly flies the Canvas camera to focus that Task's card.
 */

import { Fragment, useId, useMemo, useRef, useState } from "react";
import type { RefObject } from "react";
import { ArrowUpRight, ChevronRight, ChevronsUpDown, Search, X } from "lucide-react";

import type { WorkerRecord } from "../../api/types";
import { formatDuration, formatProgressCounts, formatRelativeTime, TASK_STATUS_META, TASK_STATUSES } from "../../format";
import { shortId } from "../../model/shortId";
import type { TreeRow } from "../../model/taskTree";
import { workerLabel } from "../../model/workerPresence";
import { useEscapeLayer } from "../../state/useEscapeLayer";
import { useModalFocus } from "../../state/useModalFocus";
import { TaskStatusBadge } from "../StatusBadge";
import { Kbd } from "../Kbd";
import { HarnessGlyph } from "../workers/WorkerInventory";

export interface TaskListPanelProps {
  readonly rows: readonly TreeRow[];
  readonly workers: readonly WorkerRecord[];
  readonly selectedTaskId: string | null;
  readonly allExpanded: boolean;
  readonly hasTreeRows: boolean;
  readonly filterActive: boolean;
  readonly focusWorkerName?: string | null;
  readonly onClearWorkerFilter?: () => void;
  readonly onSelectTask: (taskId: string) => void;
  /** `focus` is true for the keyboard path (Shift+Enter), which hands focus to
      the detail panel; a pointer click leaves focus where it is. */
  readonly onOpenDetail?: (taskId: string, options?: { readonly focus?: boolean }) => void;
  readonly onToggleExpand: (taskId: string) => void;
  readonly onToggleExpandAll: () => void;
  readonly onClearFilters: () => void;
  readonly onClose: () => void;
  readonly returnFocusRef?: RefObject<HTMLElement | null>;
}

export function TaskListPanel({
  rows,
  workers,
  selectedTaskId,
  allExpanded,
  hasTreeRows,
  filterActive,
  focusWorkerName = null,
  onClearWorkerFilter,
  onSelectTask,
  onOpenDetail,
  onToggleExpand,
  onToggleExpandAll,
  onClearFilters,
  onClose,
  returnFocusRef,
}: TaskListPanelProps) {
  const treeId = useId();
  const [query, setQuery] = useState("");
  const [focusedTaskId, setFocusedTaskId] = useState<string | null>(selectedTaskId);
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const { panelRef, onKeyDown: onPanelKeyDown } = useModalFocus<HTMLElement>({
    open: true,
    initialFocusRef: searchInputRef,
    returnFocusRef,
  });
  const workerById = useMemo(() => {
    const map = new Map<string, WorkerRecord>();
    for (const worker of workers) map.set(worker.workerId, worker);
    return map;
  }, [workers]);

  const trimmed = query.trim().toLowerCase();
  const visibleRows = useMemo(() => {
    const matches = !trimmed ? rows : rows.filter((row) => {
      const worker = row.task.claimedWorkerId ? workerById.get(row.task.claimedWorkerId) : undefined;
      const haystack = [
        row.title,
        row.id,
        row.status,
        worker ? workerLabel(worker) : "",
      ]
        .join(" ")
        .toLowerCase();
      return haystack.includes(trimmed);
    });
    return TASK_STATUSES.flatMap(status => matches.filter(row => row.status === status));
  }, [rows, trimmed, workerById]);

  const activeTaskId =
    visibleRows.find((row) => row.id === (focusedTaskId ?? selectedTaskId))?.id ??
    visibleRows[0]?.id ??
    null;
  const activeDescendantId = activeTaskId ? `${treeId}-row-${activeTaskId}` : undefined;

  function highlight(index: number, moveFocus: boolean): void {
    const row = visibleRows[index];
    if (!row) return;
    setFocusedTaskId(row.id);
    const element = document.getElementById(`${treeId}-row-${row.id}`);
    element?.scrollIntoView?.({ block: "nearest" });
    if (moveFocus) element?.focus({ preventScroll: true });
  }

  const activateTask = (taskId: string | null, openDetail: boolean): void => {
    if (!taskId) return;
    if (openDetail && onOpenDetail) {
      onOpenDetail(taskId, { focus: true });
    } else {
      onSelectTask(taskId);
    }
  };

  useEscapeLayer(true, onClose);

  const handleDialogKeyDown = (event: React.KeyboardEvent<HTMLElement>): void => {
    onPanelKeyDown(event);
    if (event.defaultPrevented || !visibleRows.length || event.nativeEvent.isComposing) return;
    const target = event.target;
    const inSearch = target === searchInputRef.current;
    const row = target instanceof Element ? target.closest('[role="treeitem"]') : null;
    if (!inSearch && !row) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const current = visibleRows.findIndex((item) => item.id === activeTaskId);
      const next = current + (event.key === "ArrowDown" ? 1 : -1);
      highlight(Math.max(0, Math.min(next, visibleRows.length - 1)), !inSearch);
    } else if (!inSearch && (event.key === "Home" || event.key === "End")) {
      event.preventDefault();
      highlight(event.key === "Home" ? 0 : visibleRows.length - 1, true);
    } else if ((inSearch || row === target) && (event.key === "Enter" || (!inSearch && event.key === " "))) {
      event.preventDefault();
      activateTask(activeTaskId, event.shiftKey);
    }
  };

  return (
    <div
      className="workspace-list-backdrop"
      role="presentation"
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <section
        ref={panelRef}
        className="workspace-list-panel"
        role="dialog"
        aria-modal="true"
        aria-label="Task list"
        tabIndex={-1}
        onKeyDown={handleDialogKeyDown}
      >
      <header className="list-panel-head">
        <div className="list-panel-title-group">
          <h2 className="list-panel-title">Tasks</h2>
          <span className="list-panel-count tabular">{visibleRows.length}</span>
        </div>
        <div className="list-panel-actions">
          {hasTreeRows ? (
            <button
              type="button"
              className="icon-button"
              title={allExpanded ? "Collapse all subtasks" : "Expand all subtasks"}
              aria-label={allExpanded ? "Collapse all subtasks" : "Expand all subtasks"}
              onClick={onToggleExpandAll}
            >
              <ChevronsUpDown size={14} strokeWidth={1.75} aria-hidden="true" />
            </button>
          ) : null}
          <button
            type="button"
            className="icon-button"
            title="Close list panel"
            aria-label="Close list panel"
            onClick={onClose}
          >
            <X size={14} strokeWidth={1.75} aria-hidden="true" />
          </button>
        </div>
      </header>

      {focusWorkerName ? (
        <div className="list-panel-scope">
          <span className="truncate">Worker: {focusWorkerName}</span>
          {onClearWorkerFilter ? (
            <button
              type="button"
              className="list-panel-scope-clear"
              onClick={onClearWorkerFilter}
            >
              Clear
            </button>
          ) : null}
        </div>
      ) : null}

      <div className="list-panel-search-wrap">
        <label className="list-panel-search">
          <Search size={12} strokeWidth={1.75} aria-hidden="true" />
          <input
            ref={searchInputRef}
            type="search"
            role="combobox"
            aria-autocomplete="list"
            aria-expanded={visibleRows.length > 0}
            aria-controls={treeId}
            aria-activedescendant={activeDescendantId}
            className="list-panel-search-input"
            placeholder="Filter tasks…"
            aria-label="Filter tasks in list"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
          />
        </label>
      </div>

      <div className="list-panel-body">
        <div className="list-panel-col-head" aria-hidden="true">
          <span>Task</span>
          <span className="list-panel-col-head-meta">
            <span className="list-panel-slot-worker">Worker</span>
            <span className="list-panel-slot-steps">Steps</span>
            <span className="list-panel-slot-duration">Duration</span>
            <span className="list-panel-slot-time">Updated</span>
            <span className="list-panel-slot-action" />
          </span>
        </div>

        {visibleRows.length === 0 ? (
          <div className="list-panel-empty">
            <p>{trimmed !== "" ? "No matching Tasks." : "No Tasks in current scope."}</p>
            {trimmed !== "" ? (
              <button type="button" className="button button-sm" onClick={() => setQuery("")}>
                Clear search
              </button>
            ) : filterActive ? (
              <button type="button" className="button button-sm" onClick={onClearFilters}>
                Clear filters
              </button>
            ) : null}
          </div>
        ) : (
          <ul id={treeId} className="list-panel-rows" role="tree" aria-label="Task list">
            {visibleRows.map((row, index) => {
              const selected = row.id === activeTaskId;
              const isTabStop = row.id === activeTaskId;
              const progressSummary =
                "progressSummary" in row.task ? row.task.progressSummary : null;
              const progress =
                progressSummary !== null ? formatProgressCounts(progressSummary) : null;
              const duration =
                row.task.finishedAtMs !== null &&
                Number.isFinite(row.task.createdAtMs) &&
                Number.isFinite(row.task.finishedAtMs)
                  ? formatDuration(row.task.createdAtMs, row.task.finishedAtMs)
                  : "";
              const executorKind = row.task.executorKind;
              const claimedWorker = row.task.claimedWorkerId
                ? workerById.get(row.task.claimedWorkerId)
                : undefined;
              const workerName = claimedWorker
                ? workerLabel(claimedWorker)
                : row.task.claimedWorkerId
                  ? shortId(row.task.claimedWorkerId)
                  : "";
              const indent = trimmed !== "" ? 0 : Math.min(row.depth, 5) * 14;
              const isArchived =
                row.task.archivedAtMs != null && Number.isFinite(row.task.archivedAtMs);
              const focusRow = (): void => {
                setFocusedTaskId(row.id);
                onSelectTask(row.id);
              };
              return (
                <Fragment key={row.id}>
                {visibleRows[index - 1]?.status !== row.status && <li className="list-panel-status-heading" role="presentation">{TASK_STATUS_META[row.status].label}</li>}
                <li role="none">
                  <div
                    id={`${treeId}-row-${row.id}`}
                    role="treeitem"
                    aria-selected={selected}
                    aria-level={row.depth + 1}
                    aria-expanded={trimmed === "" && row.hasChildren ? row.expanded : undefined}
                    data-task-id={row.id}
                    data-selected={selected ? "true" : undefined}
                    data-muted={filterActive && !row.matchesFilter ? "true" : undefined}
                    data-archived={isArchived ? "true" : undefined}
                    className="list-panel-row"
                    tabIndex={isTabStop ? 0 : -1}
                    onFocus={() => setFocusedTaskId(row.id)}
                    onClick={focusRow}
                  >
                    <span className="list-panel-task-cell" style={{ paddingInlineStart: indent }}>
                      {trimmed === "" && row.hasChildren ? (
                        <button
                          type="button"
                          className="list-panel-expand"
                          aria-expanded={row.expanded}
                          aria-label={row.expanded ? "Collapse subtasks" : "Expand subtasks"}
                          onClick={(event) => {
                            event.stopPropagation();
                            onToggleExpand(row.id);
                          }}
                        >
                          <ChevronRight
                            size={12}
                            className="list-panel-chevron"
                            data-expanded={row.expanded ? "true" : undefined}
                            aria-hidden="true"
                          />
                        </button>
                      ) : (
                        <span className="list-panel-expand-spacer" aria-hidden="true" />
                      )}

                      <TaskStatusBadge status={row.status} variant="icon" />

                      <span className="list-panel-row-title" title={`${row.title} (${shortId(row.id)})`}>
                        {row.title}
                      </span>
                      {isArchived ? (
                        <span
                          className="list-panel-archived-tag"
                          title={`Archived ${new Date(row.task.archivedAtMs!).toLocaleString()}`}
                        >
                          Archived
                        </span>
                      ) : null}
                    </span>
                    <span className="list-panel-row-meta tabular">
                      <span className="list-panel-slot-worker" title={workerName || undefined}>
                        {executorKind && <span className="worker-harness-pill-icon" data-kind={executorKind} aria-hidden="true">
                          <HarnessGlyph kind={executorKind} />
                        </span>}
                        <span className="truncate">{workerName || "—"}</span>
                      </span>
                      <span className="list-panel-slot-steps">
                        {progress ?? "—"}
                      </span>
                      <span className="list-panel-slot-duration">
                        {duration || "—"}
                      </span>
                      <span className="list-panel-slot-time">
                        {formatRelativeTime(row.task.updatedAtMs)}
                      </span>
                      {onOpenDetail ? (
                        <button
                          type="button"
                          className="list-panel-detail-btn"
                          title="Open Task detail (Shift+Enter)"
                          aria-label={`Open detail for ${row.title}`}
                          onClick={(event) => {
                            event.stopPropagation();
                            setFocusedTaskId(row.id);
                            onOpenDetail(row.id);
                          }}
                        >
                          <ArrowUpRight size={13} strokeWidth={1.75} aria-hidden="true" />
                        </button>
                      ) : null}
                    </span>
                  </div>
                </li>
                </Fragment>
              );
            })}
          </ul>
        )}
      </div>
      <footer className="list-panel-keyboard">
        <span className="list-panel-key">
          <Kbd>↑</Kbd>
          <Kbd>↓</Kbd>
          <span>Navigate</span>
        </span>
        <span className="list-panel-key">
          <Kbd>Enter</Kbd>
          <span>Locate on canvas</span>
        </span>
        <span className="list-panel-key">
          <Kbd>Shift+Enter</Kbd>
          <span>Open details</span>
        </span>
        <span className="list-panel-key">
          <Kbd>Esc</Kbd>
          <span>Close</span>
        </span>
      </footer>
      </section>
    </div>
  );
}
