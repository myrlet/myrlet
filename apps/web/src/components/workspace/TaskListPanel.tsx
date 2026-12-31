import { Button, IconButton } from "../../shared/ui/Button";
import "./finder.css";
/** The task finder preserves the filtered display order for workbench stepping. */

import { useCallback, useDeferredValue, useId, useMemo, useRef, useState } from "react";
import { ArchiveToggle } from "./ArchiveToggle";
import type { ComponentProps, RefObject } from "react";
import { ChevronsDownUp, ChevronsUpDown, Search, X } from "lucide-react";

import type { WorkerRecord } from "../../api/types";
import { TaskListRow } from "./TaskListRow";
import { useFinderRows } from "./useFinderRows";
import type { TreeRow } from "../../model/taskTree";
import { Dialog } from "../../shared/ui/Dialog";
import { Kbd } from "../Kbd";
import { SearchTrail } from "../TrailAnt";

export interface FinderPosition {
  readonly query: string;
  readonly taskId: string;
  readonly top: number;
  readonly inSearch: boolean;
}

export interface TaskListPanelProps {
  readonly positionRef?: RefObject<FinderPosition | null>;
  readonly rows: readonly TreeRow[];
  readonly getSearchRows?: () => readonly TreeRow[];
  readonly locateLabel?: string;
  readonly canvasTaskIds?: ReadonlySet<string>;
  readonly archiveToggle?: ComponentProps<typeof ArchiveToggle>;
  readonly workers: readonly WorkerRecord[];
  readonly selectedTaskId: string | null;
  readonly allExpanded: boolean;
  readonly hasTreeRows: boolean;
  readonly filterActive: boolean;
  readonly filterLabel?: string;
  readonly focusWorkerName?: string | null;
  readonly onClearWorkerFilter?: () => void;
  readonly onSelectTask: (taskId: string) => void;
  readonly onOpenDetail?: (taskId: string, order: string[]) => void;
  readonly onToggleExpand: (taskId: string) => void;
  readonly onToggleExpandAll: () => void;
  readonly onClearFilters: () => void;
  readonly onClose: () => void;
  readonly returnFocusRef?: RefObject<HTMLElement | null>;
}

export function TaskListPanel({
  positionRef,
  rows,
  getSearchRows,
  canvasTaskIds,
  locateLabel = "Locate on canvas",
  archiveToggle,
  workers,
  selectedTaskId,
  allExpanded,
  hasTreeRows,
  filterActive,
  filterLabel,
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
  const [saved] = useState(() => positionRef?.current);
  const [query, setQuery] = useState(saved?.query ?? "");
  const deferredQuery = useDeferredValue(query);
  const [focusedTaskId, setFocusedTaskId] = useState<string | null>(saved?.taskId ?? selectedTaskId);
  const bodyRef = useRef<HTMLDivElement | null>(null);
  const rowRef = useRef<HTMLDivElement | null>(null);
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const { trimmed, visibleRows, models, hasPr, matches } = useFinderRows(
    deferredQuery, workers, rows, filterActive, getSearchRows,
  );
  const searching = !!trimmed;
  const contextRows = visibleRows.length - matches;
  const ids = useMemo(() => visibleRows.map(row => row.id), [visibleRows]);
  const focused = focusedTaskId ?? selectedTaskId;
  const activeTaskId = (focused && ids.includes(focused) ? focused : undefined) ??
    (filterActive ? visibleRows.find(row => row.matchesFilter)?.id : undefined) ?? ids[0] ?? null;
  const canLocate = !!activeTaskId && (!canvasTaskIds || canvasTaskIds.has(activeTaskId));
  const [restoreRow] = useState(() => saved && !saved.inSearch && ids.includes(saved.taskId));
  const activeDescendantId = activeTaskId ? `${treeId}-row-${activeTaskId}` : undefined;
  const attachBody = useCallback((body: HTMLDivElement | null) => {
    bodyRef.current = body;
    if (!saved || !body) return;
    body.scrollTop = saved.top;
    rowRef.current = body.querySelector('[role="treeitem"][aria-selected="true"]');
    rowRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [saved]);

  function highlight(index: number, moveFocus: boolean): void {
    const id = ids[index];
    if (!id) return;
    setFocusedTaskId(id);
    const element = document.getElementById(`${treeId}-row-${id}`);
    element?.scrollIntoView?.({ block: "nearest" });
    if (moveFocus) element?.focus({ preventScroll: true });
  }

  const activateTask = (taskId: string | null, openDetail: boolean): void => {
    if (!taskId) return;
    if (openDetail && onOpenDetail) {
      if (positionRef) positionRef.current = {
        query, taskId, top: bodyRef.current?.scrollTop ?? 0,
        inSearch: document.activeElement === searchInputRef.current,
      };
      onOpenDetail(taskId, ids);
    } else {
      onSelectTask(taskId);
    }
  };

  function clearSearch() {
    setQuery("");
    searchInputRef.current?.focus({ preventScroll: true });
  }

  const clearOnEscape = (event: React.KeyboardEvent<HTMLElement>) => {
    if (event.key !== "Escape" || !query || event.nativeEvent.isComposing) return;
    event.preventDefault();
    event.stopPropagation();
    clearSearch();
  };

  const handleDialogKeyDown = (event: React.KeyboardEvent<HTMLElement>): void => {
    if (event.defaultPrevented || event.nativeEvent.isComposing || event.metaKey || event.ctrlKey || event.altKey || !ids.length) return;
    if (event.shiftKey && event.key !== "Enter" && event.key !== " ") return;
    const target = event.target;
    const inSearch = target === searchInputRef.current;
    const row = target instanceof Element ? target.closest('[role="treeitem"]') : null;
    if (!inSearch && !row) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const current = activeTaskId ? ids.indexOf(activeTaskId) : -1;
      const next = current + (event.key === "ArrowDown" ? 1 : -1);
      highlight(Math.max(0, Math.min(next, ids.length - 1)), !inSearch);
    } else if (row === target && !searching && (event.key === "ArrowLeft" || event.key === "ArrowRight")) {
      event.preventDefault();
      const index = visibleRows.findIndex(item => item.id === activeTaskId);
      const current = visibleRows[index];
      if (!current) return;
      const right = event.key === "ArrowRight";
      if (!filterActive && current.hasChildren && current.expanded !== right) onToggleExpand(current.id);
      else if (right && visibleRows[index + 1]?.parentTaskId === current.id) highlight(index + 1, true);
      else if (!right && current.parentTaskId) {
        const parent = visibleRows.findIndex(item => item.id === current.parentTaskId);
        if (parent >= 0) highlight(parent, true);
      }
    } else if (!inSearch && (event.key === "Home" || event.key === "End")) {
      event.preventDefault();
      highlight(event.key === "Home" ? 0 : ids.length - 1, true);
    } else if ((inSearch || row === target) && (event.key === "Enter" || (!inSearch && event.key === " "))) {
      event.preventDefault();
      if (!event.shiftKey || canLocate) activateTask(activeTaskId, !event.shiftKey);
    }
  };

  return (
    <Dialog
      instant
      className="workspace-list-panel top-[var(--finder-top)] mb-auto mt-0"
      label="Task list"
      onClose={onClose}
      returnFocus={returnFocusRef}
      initialFocus={restoreRow ? rowRef : searchInputRef}
      onKeyDown={handleDialogKeyDown}
    >
      <header className="list-panel-head" onKeyDown={clearOnEscape}>
        <div className="list-panel-title-group" aria-live="polite" aria-atomic="true">
          <h2 className="list-panel-title">{searching ? "Results" : "Tasks"}</h2>
          <span className="list-panel-count tabular" title={contextRows
            ? `${matches} matching · ${contextRows} ${contextRows === 1 ? "parent" : "parents"} shown for context`
            : undefined}>{searching ? ids.length : matches}</span>
        </div>
        <div className="list-panel-actions">
          {archiveToggle && <ArchiveToggle {...archiveToggle} />}
          {hasTreeRows && !searching && !filterActive ? (
            <IconButton
              title={allExpanded ? "Collapse all subtasks" : "Expand all subtasks"}
              label={allExpanded ? "Collapse all subtasks" : "Expand all subtasks"}
              onClick={onToggleExpandAll}
            >
              {allExpanded ? <ChevronsDownUp size={14} aria-hidden /> : <ChevronsUpDown size={14} aria-hidden />}
            </IconButton>
          ) : null}
          <IconButton
            title="Close list panel"
            label="Close list panel"
            onClick={onClose}
          >
            <X size={14} strokeWidth={1.75} aria-hidden="true" />
          </IconButton>
        </div>
      </header>

      {filterActive && filterLabel && (
        <div className="list-panel-scope" onKeyDown={clearOnEscape}>
          <span className="truncate" title={filterLabel}>{filterLabel}</span>
          {contextRows > 0 && <span className="list-context-count">+{contextRows} {contextRows === 1 ? "parent" : "parents"}</span>}
          <button type="button" className="list-panel-scope-clear" onClick={() => {
            onClearFilters();
            searchInputRef.current?.focus({ preventScroll: true });
          }}>Clear filters</button>
        </div>
      )}
      {focusWorkerName ? (
        <div className="list-panel-scope" onKeyDown={clearOnEscape}>
          <span className="truncate">Worker: {focusWorkerName}</span>
          {onClearWorkerFilter ? (
            <button type="button" className="list-panel-scope-clear" onClick={() => {
              onClearWorkerFilter();
              searchInputRef.current?.focus({ preventScroll: true });
            }}>
              Clear
            </button>
          ) : null}
        </div>
      ) : null}

      <div className="list-panel-search-wrap" onKeyDown={clearOnEscape}>
        <label className="list-panel-search">
          <Search size={12} strokeWidth={1.75} aria-hidden="true" />
          <input
            ref={searchInputRef}
            type="search"
            role="combobox"
            aria-autocomplete="list"
            aria-expanded={ids.length > 0}
            aria-haspopup="tree"
            aria-controls={ids.length ? treeId : undefined}
            aria-activedescendant={activeDescendantId}
            className="list-panel-search-input"
            placeholder="Task, @handle, ID…"
            aria-label="Search tasks"
            value={query}
            onChange={event => setQuery(event.target.value)}
          />
        </label>
      </div>

      <div className="list-panel-body" ref={attachBody} onKeyDown={clearOnEscape}>
        {visibleRows.length > 0 && <div className="list-panel-col-head" aria-hidden="true">
          <span>{searching ? `Matches (${matches})` : "Title"}</span>
          {!searching && <span className="list-panel-col-head-meta">
            <span>Status</span>
            <span className="list-panel-slot-worker">Worker</span>
            <span className="list-panel-slot-steps">Steps</span>
            {hasPr && <span className="list-panel-pr">PR</span>}
            <span className="list-panel-slot-duration" title="Measured execution time across rounds">Active</span>
            <span className="list-panel-slot-time">Updated</span>
            <span className="list-panel-slot-action" />
          </span>}
        </div>}

        {ids.length === 0 ? (
          <div className="list-panel-empty">
            {searching && <SearchTrail />}
            <p role="status">{searching ? "No matching tasks" : "No tasks in this view"}</p>
            {trimmed !== "" ? (
              <Button size="sm" onClick={clearSearch}>
                Clear search
              </Button>
            ) : filterActive && !filterLabel ? (
              <Button size="sm" onClick={onClearFilters}>
                Clear filters
              </Button>
            ) : null}
          </div>
        ) : (
          <ul id={treeId} className="list-panel-rows" data-searching={searching || undefined} data-pr={searching ? undefined : hasPr ? "true" : "false"} data-tree={hasTreeRows && !searching || undefined} role="tree" aria-label="Task list">
            {visibleRows.map((row, index) => (
              <TaskListRow key={row.id} row={row} model={models[index]} treeId={treeId}
                selected={row.id === activeTaskId} filterActive={filterActive} query={trimmed}
                hasPr={hasPr} showDetail={!!onOpenDetail} onFocus={setFocusedTaskId}
                onOpen={id => activateTask(id, true)} onToggleExpand={onToggleExpand} />
            ))}
          </ul>
        )}
      </div>
      {ids.length > 0 && <footer className="list-panel-keyboard">
        <span className="list-panel-key">
          <Kbd>↑</Kbd>
          <Kbd>↓</Kbd>
          <span>Navigate</span>
        </span>
        {canLocate && (
          <span className="list-panel-key">
            <Kbd>Shift+Enter</Kbd>
            <span>{locateLabel}</span>
          </span>
        )}
        <span className="list-panel-key">
          <Kbd>Enter</Kbd>
          <span>Open details</span>
        </span>
        <span className="list-panel-key">
          <Kbd>Esc</Kbd>
          <span>{query ? "Clear search" : "Close"}</span>
        </span>
      </footer>}
    </Dialog>
  );
}
