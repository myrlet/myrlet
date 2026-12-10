/**
 * Floating Task List Panel — a lightweight, collapsible outline panel that sits
 * alongside the live Canvas without replacing it. Clicking any Task selects it
 * and smoothly flies the Canvas camera to focus that Task's card.
 */

import { useId, useMemo, useRef, useState } from "react";
import type { RefObject } from "react";
import { ArrowUpRight, ChevronRight, ChevronsUpDown, Search, X } from "lucide-react";

import type { WorkerRecord } from "../../api/types";
import { formatDuration, formatProgressCounts, formatRelativeTime } from "../../format";
import { shortId } from "../../model/shortId";
import type { TreeRow } from "../../model/taskTree";
import { workerLabel } from "../../model/workerPresence";
import { useEscapeLayer } from "../../state/useEscapeLayer";
import { useModalFocus } from "../../state/useModalFocus";
import { TaskStatusBadge } from "../StatusBadge";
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
  readonly onOpenDetail?: (taskId: string) => void;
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
    fallbackRef: returnFocusRef,
  });
  const workerById = useMemo(() => {
    const map = new Map<string, WorkerRecord>();
    for (const worker of workers) map.set(worker.workerId, worker);
    return map;
  }, [workers]);

  const trimmed = query.trim().toLowerCase();
  const visibleRows = useMemo(() => {
    if (trimmed === "") return rows;
    return rows.filter((row) => {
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
  }, [rows, trimmed, workerById]);

  const activeTaskId =
    visibleRows.find((row) => row.id === (focusedTaskId ?? selectedTaskId))?.id ??
    visibleRows[0]?.id ??
    null;
  const activeDescendantId = activeTaskId ? `${treeId}-row-${activeTaskId}` : undefined;

  const moveActive = (delta: 1 | -1, focusRowElement: boolean): void => {
    if (visibleRows.length === 0) return;
    const current = visibleRows.findIndex((row) => row.id === activeTaskId);
    const nextIndex =
      current < 0
        ? delta === 1
          ? 0
          : visibleRows.length - 1
        : Math.min(visibleRows.length - 1, Math.max(0, current + delta));
    const nextRow = visibleRows[nextIndex];
    if (!nextRow) return;
    setFocusedTaskId(nextRow.id);
    const rowEl = document.querySelector<HTMLElement>(
      `.list-panel-row[data-task-id="${nextRow.id}"]`,
    );
    rowEl?.scrollIntoView({ block: "nearest" });
    if (focusRowElement) {
      rowEl?.focus();
    }
  };

  const activateTask = (taskId: string | null, openDetail: boolean): void => {
    if (!taskId) return;
    if (openDetail && onOpenDetail) {
      onOpenDetail(taskId);
    } else {
      onSelectTask(taskId);
    }
  };

  useEscapeLayer(true, onClose);

  const handleDialogKeyDown = (event: React.KeyboardEvent<HTMLElement>): void => {
    onPanelKeyDown(event);
    if (event.defaultPrevented || visibleRows.length === 0) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      moveActive(event.key === "ArrowDown" ? 1 : -1, false);
    } else if (event.key === "Home" || event.key === "End") {
      if (event.target instanceof HTMLInputElement) return;
      event.preventDefault();
      const edge = event.key === "Home" ? visibleRows[0] : visibleRows[visibleRows.length - 1];
      if (edge) {
        setFocusedTaskId(edge.id);
        document
          .querySelector<HTMLElement>(`.list-panel-row[data-task-id="${edge.id}"]`)
          ?.scrollIntoView({ block: "nearest" });
      }
    } else if (event.key === "Enter" && activeTaskId) {
      if (event.target instanceof HTMLButtonElement) return;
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
            onKeyDown={(event) => {
              if (visibleRows.length === 0) return;
              if (event.key === "ArrowDown" || event.key === "ArrowUp") {
                event.preventDefault();
                moveActive(event.key === "ArrowDown" ? 1 : -1, false);
              } else if (event.key === "Enter") {
                if (activeTaskId) {
                  event.preventDefault();
                  activateTask(activeTaskId, event.shiftKey);
                }
              }
            }}
          />
        </label>
      </div>

      <div className="list-panel-col-head" aria-hidden="true">
        <span>Task</span>
        <span className="list-panel-col-head-meta">
          <span className="list-panel-slot-worker">Worker</span>
          <span className="list-panel-slot-avatar" />
          <span className="list-panel-slot-steps">Steps</span>
          <span className="list-panel-slot-duration">Duration</span>
          <span className="list-panel-slot-time">Updated</span>
          <span className="list-panel-slot-action" />
        </span>
      </div>

      <div className="list-panel-body">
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
            {visibleRows.map((row) => {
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
              const spaceId = "spaceId" in row.task ? row.task.spaceId : row.task.task.spaceId;
              const isArchived =
                row.task.archivedAtMs != null && Number.isFinite(row.task.archivedAtMs);
              const focusRow = (): void => {
                setFocusedTaskId(row.id);
                onSelectTask(row.id);
              };
              return (
                <li key={row.id} role="none">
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
                    style={{ paddingInlineStart: `${10 + indent}px` }}
                    tabIndex={isTabStop ? 0 : -1}
                    onClick={focusRow}
                    onKeyDown={(event) => {
                      if (event.target !== event.currentTarget) return;
                      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
                        event.preventDefault();
                        moveActive(event.key === "ArrowDown" ? 1 : -1, true);
                      } else if (event.key === "Home" || event.key === "End") {
                        event.preventDefault();
                        const edge =
                          event.key === "Home"
                            ? visibleRows[0]
                            : visibleRows[visibleRows.length - 1];
                        if (edge) {
                          setFocusedTaskId(edge.id);
                          const edgeEl = document.querySelector<HTMLElement>(
                            `.list-panel-row[data-task-id="${edge.id}"]`,
                          );
                          edgeEl?.scrollIntoView({ block: "nearest" });
                          edgeEl?.focus();
                        }
                      } else if (event.key === "Enter" || event.key === " ") {
                        event.preventDefault();
                        setFocusedTaskId(row.id);
                        activateTask(row.id, event.shiftKey);
                      }
                    }}
                  >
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
                    {spaceId ? (
                      <span className="list-panel-space-tag" title={`Space: ${spaceId}`}>
                        {spaceId}
                      </span>
                    ) : null}
                    {isArchived ? (
                      <span
                        className="list-panel-archived-tag"
                        title={`Archived ${new Date(row.task.archivedAtMs!).toLocaleString()}`}
                      >
                        Archived
                      </span>
                    ) : null}

                    <span className="list-panel-row-meta tabular">
                      <span className="list-panel-slot-worker truncate" title={workerName || undefined}>
                        {workerName}
                      </span>
                      <span className="list-panel-slot-avatar" aria-hidden="true">
                        {executorKind ? (
                          <span className="worker-harness-pill-icon" data-kind={executorKind}>
                            <HarnessGlyph kind={executorKind} />
                          </span>
                        ) : null}
                      </span>
                      <span className="list-panel-slot-steps">
                        {progress ?? ""}
                      </span>
                      <span className="list-panel-slot-duration">
                        {duration}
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
              );
            })}
          </ul>
        )}
      </div>
      </section>
    </div>
  );
}
