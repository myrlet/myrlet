import { Button, IconButton } from "../../shared/ui/Button";
import "./finder.css";
/** The task finder preserves the filtered display order for workbench stepping. */

import { WorkerMark } from "../workers/WorkerMark";
import { useCallback, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ArchiveToggle } from "./ArchiveToggle";
import type { ComponentProps, RefObject } from "react";
import { ArrowUpRight, CalendarClock, ChevronRight, ChevronsDownUp, ChevronsUpDown, Search, X } from "lucide-react";

import { useHubSearch, type SearchSession } from "../../state/useHubSearch";
import { useWorkspaceStore } from "../../state/useWorkspaceStore";
import { SearchExcerpt, SearchHit } from "./SearchHit";
import type { SearchResult, WorkerRecord } from "../../api/types";
import { selectTaskPresentation } from "../../model/taskPresentation";
import { useTaskCardFacts } from "../../state/TaskCardFacts";
import { useTaskClock } from "../../state/TaskClockContext";
import { liveActiveMs } from "../../model/dispatch";
import { useDispatchFacts } from "../../state/DispatchContext";
import { formatCount, formatDuration, taskStateMeta } from "../../format";
import { isTaskArchived } from "../../model/taskFilters";
import { shortId } from "../../model/shortId";
import { buildTaskTreeRows, type TreeRow } from "../../model/taskTree";
import { workerLabel } from "../../model/workerPresence";
import { Dialog } from "../../shared/ui/Dialog";
import { TaskStatusBadge } from "../StatusBadge";
import { Kbd } from "../Kbd";
import { SearchTrail } from "../TrailAnt";
import { HarnessGlyph, harnessName } from "../workers/WorkerInventory";

const HUB_KINDS = [
  [undefined, "All"], ["task", "Tasks & results"], ["message", "Chat"], ["doc", "Documents"],
] as const;

function hitKey(hit: SearchResult): string {
  return hit.kind === "task" ? hit.id : `${hit.kind}:${hit.id}`;
}

interface FinderResult {
  readonly key: string;
  readonly hit: SearchResult;
  readonly row?: TreeRow;
}

export interface FinderPosition {
  readonly kind?: SearchResult["kind"];
  readonly query: string;
  readonly taskId: string;
  readonly top: number;
  readonly inSearch: boolean;
}

export interface TaskListPanelProps {
  readonly searchSession?: SearchSession;
  readonly positionRef?: RefObject<FinderPosition | null>;
  readonly rows: readonly TreeRow[];
  readonly getSearchRows?: () => readonly TreeRow[];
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
  searchSession,
  rows,
  getSearchRows,
  canvasTaskIds,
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
  const [kind, setKind] = useState(saved?.kind);
  const [query, setQuery] = useState(saved?.query ?? "");
  const [focusedTaskId, setFocusedTaskId] = useState<string | null>(saved?.taskId ?? selectedTaskId);
  const bodyRef = useRef<HTMLDivElement | null>(null);
  const rowRef = useRef<HTMLDivElement | null>(null);
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const workerById = useMemo(() => {
    const map = new Map<string, WorkerRecord>();
    for (const worker of workers) map.set(worker.workerId, worker);
    return map;
  }, [workers]);

  const facts = useTaskCardFacts();
  const nowMs = useTaskClock();
  const { observations, byId } = useDispatchFacts();
  const trimmed = query.trim().toLowerCase();
  const searching = trimmed.length > 0;
  // A query searches the whole Hub, including matches outside this Space's tree.
  const archivedCount = useMemo(
    () => searching && byId.size ? Array.from(byId.values()).filter(isTaskArchived).length : archiveToggle?.count ?? 0,
    [searching, byId, archiveToggle?.count],
  );
  const searchRows = useMemo(
    () => searching && getSearchRows ? getSearchRows() : rows,
    [searching, getSearchRows, rows],
  );
  const visibleRows = useMemo(() => {
    // Ancestors contextualize the tree, but never become search matches
    // themselves when the active status or perspective excludes them.
    if (!trimmed) return searchRows;
    if (kind) return [];
    return searchRows.filter((row) => {
      if (filterActive && !row.matchesFilter) return false;
      const worker = row.task.claimedWorkerId ? workerById.get(row.task.claimedWorkerId) : undefined;
      const executor = row.task.executorKind;
      const cached = facts.factsById.get(row.id);
      const handle = "task" in row.task ? row.task.task.handle : row.task.handle ??
        (cached && cached.updatedAtMs >= row.task.updatedAtMs ? cached.handle : null);
      if (handle && `@${handle}`.toLowerCase().includes(trimmed)) return true;
      return [row.title, row.id, taskStateMeta(row).label, worker ? workerLabel(worker) : "", executor && harnessName(executor)]
        .join(" ").toLowerCase().includes(trimmed);
    });
  }, [filterActive, searchRows, trimmed, workerById, facts.factsById, kind]);
  const matches = filterActive ? visibleRows.filter(row => row.matchesFilter).length : visibleRows.length;
  const contextRows = visibleRows.length - matches;

  const { results: hits, status } = useHubSearch(searchSession, query.trim(), kind);
  // One task row model for local matches and Hub task hits. Enrich a match by ID
  // from the loaded tree rows or Snapshot summary; never issue a second request.
  const { resultItems, excerpts } = useMemo(() => {
    const excerpts = new Map<string, string>();
    const localIds = new Set(visibleRows.map(row => row.id));
    const rowsById = new Map(searchRows.map(row => [row.id, row]));
    const seenTasks = new Set<string>();
    const resultItems: FinderResult[] = [];
    for (const hit of hits) {
      if (kind && hit.kind !== kind) continue;
      if (hit.kind !== "task") {
        resultItems.push({ key: hitKey(hit), hit });
        continue;
      }
      const task = byId.get(hit.id);
      const row = rowsById.get(hit.id) ?? (task ? buildTaskTreeRows([task], new Set())[0] : undefined);
      const archive = task ?? row?.task;
      if (archiveToggle?.included === false && archive && isTaskArchived(archive)) continue;
      if (seenTasks.has(hit.id)) continue;
      seenTasks.add(hit.id);
      const title = row?.title;
      const text = hit.snippet.replace(/<\/?mark>/g, "").replace(/^…|…$/g, "").trim();
      if (title !== undefined && text && !title.includes(text)) excerpts.set(hit.id, hit.snippet);
      if (localIds.has(hit.id)) continue;
      resultItems.push({ key: hitKey(hit), hit, row });
    }
    return { resultItems, excerpts };
  }, [hits, kind, visibleRows, searchRows, byId, archiveToggle?.included]);
  const ids = [...visibleRows.map(row => row.id), ...resultItems.map(item => item.key)];
  const orderedTaskIds = [
    ...visibleRows.map(row => row.id),
    ...resultItems.filter(item => item.hit.kind === "task").map(item => item.hit.id),
  ];
  const focused = focusedTaskId ?? selectedTaskId;
  const activeTaskId = (focused && ids.includes(focused) ? focused : undefined) ??
    (filterActive ? visibleRows.find(row => row.matchesFilter)?.id : undefined) ?? ids[0] ?? null;
  const activeResultTask = activeTaskId
    ? resultItems.find(item => item.key === activeTaskId && item.row)
    : undefined;
  const activeTaskKnown = !!activeTaskId &&
    (visibleRows.some(row => row.id === activeTaskId) || !!activeResultTask);
  const canLocate = !!activeTaskId && activeTaskKnown &&
    (!canvasTaskIds || canvasTaskIds.has(activeTaskId));
  const restoreHit = useRef(!!saved && !visibleRows.some(row => row.id === saved.taskId));
  const activeDescendantId = activeTaskId ? `${treeId}-row-${activeTaskId}` : undefined;
  // Project each non-search row once; the PR column depends on the whole rendered set.
  const rowProjection = useMemo(() => {
    if (searching) return null;
    const models = new Map(visibleRows.map(row => [row.id, selectTaskPresentation(row.task, { ...facts, workerById })] as const));
    const hasPr = visibleRows.some(row => models.get(row.id)?.links.some(link => link.kind === "github_pr"));
    return { models, hasPr };
  }, [searching, visibleRows, facts, workerById]);
  const hasPr = rowProjection?.hasPr ?? false;

  const attachBody = useCallback((body: HTMLDivElement | null) => {
    bodyRef.current = body;
    if (!saved || !body) return;
    body.scrollTop = saved.top;
    rowRef.current = body.querySelector('[role="treeitem"][aria-selected="true"]');
    rowRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [saved]);

  useLayoutEffect(() => {
    const body = bodyRef.current;
    if (!body || !saved || !restoreHit.current || !hits.length) return;
    restoreHit.current = false;
    const row = body.querySelector<HTMLElement>('[role="treeitem"][aria-selected="true"]');
    if (!row || saved.taskId !== activeTaskId) return;
    body.scrollTop = saved.top;
    row.scrollIntoView?.({ block: "nearest" });
    if (!saved.inSearch && document.activeElement === searchInputRef.current) row.focus({ preventScroll: true });
  }, [hits.length, saved, activeTaskId]);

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
    const hit = hits.find(item => hitKey(item) === taskId);
    if (hit && hit.kind !== "task") {
      const term = /<mark>(.*?)<\/mark>/s.exec(hit.snippet)?.[1] ?? query.trim();
      useWorkspaceStore.getState().openSource(hit.kind === "message" ? "chat" : "documents", hit.id, hit.spaceId, term);
      return;
    }
    if (openDetail && onOpenDetail) {
      if (positionRef) positionRef.current = {
        query, kind, taskId, top: bodyRef.current?.scrollTop ?? 0,
        inSearch: document.activeElement === searchInputRef.current,
      };
      onOpenDetail(hit?.id ?? taskId, orderedTaskIds);
    } else {
      onSelectTask(hit?.id ?? taskId);
    }
  };

  function clearSearch() {
    setKind(undefined);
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

  const renderTaskRow = (row: TreeRow, result = false) => {
    const key = row.id;
    const excerpt = excerpts.get(row.id);
    const selected = key === activeTaskId;
    const model = rowProjection?.models.get(row.id) ?? selectTaskPresentation(row.task, { ...facts, workerById });
    const progress = model.progress.knownSteps > 0
      ? `${formatCount(model.progress.completedSteps)}/${formatCount(model.progress.knownSteps)}`
      : null;
    const { executorKind } = model;
    const linked = model.links.find(link => link.kind === "github_pr");
    const active = liveActiveMs(row.task, observations.get(row.id), nowMs);
    const harness = executorKind && `${model.executorPreferred ? "Preferred harness" : "Harness"} · ${harnessName(executorKind)}`;
    const workerName = model.routingPending
      ? ""
      : model.worker.kind === "preferred"
        ? `Pref ${model.worker.label}`
        : model.worker.label;
    const indent = searching ? 0 : Math.min(row.depth, 5);
    const isArchived = isTaskArchived(row.task);
    const focusRow = (): void => {
      setFocusedTaskId(key);
      activateTask(key, true);
    };
    return (
      <li key={key} role="none">
        <div
          ref={isArchived ? undefined : facts.observeCard}
          id={`${treeId}-row-${key}`}
          role="treeitem"
          aria-selected={selected}
          aria-level={searching ? 1 : row.depth + 1}
          aria-expanded={!searching && !filterActive && row.hasChildren ? row.expanded : undefined}
          data-task-id={row.id}
          data-selected={selected ? "true" : undefined}
          data-muted={!result && filterActive && !row.matchesFilter ? "true" : undefined}
          data-archived={isArchived ? "true" : undefined}
          className="list-panel-row"
          tabIndex={selected ? 0 : -1}
          onFocus={() => setFocusedTaskId(key)}
          onClick={focusRow}
        >
          <span className="list-panel-task-cell" style={{ paddingInlineStart: indent ? `calc(${indent} * var(--space-3))` : 0 }}>
            {!searching && !filterActive && row.hasChildren ? (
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
              <span className="list-panel-expand-spacer" data-child={indent > 0 || undefined} aria-hidden="true" />
            )}
            <span className="list-panel-identity">
              <span className="list-panel-row-title" title={`${row.title} (${shortId(row.id)})`}>{row.title}</span>
              {searching && (
                <span className="list-panel-task-origin mono truncate" title={`${row.id} · ${model.spaceId}`}>
                  #{row.id.slice(-6)} · {model.spaceId}
                </span>
              )}
              {searching && model.handle && `@${model.handle}`.toLowerCase().includes(trimmed) && (
                <span className="list-panel-handle mono truncate">@{model.handle}</span>
              )}
              {excerpt && <SearchExcerpt snippet={excerpt} />}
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
            <TaskStatusBadge state={row} />
            {model.status === "draft" ? (
              <span className="list-panel-schedule" title={model.signal.ariaText}>
                <CalendarClock size={13} aria-hidden /><span className="truncate">{model.signal.text}</span>
              </span>
            ) : <>
              {(!searching || workerName || executorKind) && <span className="list-panel-slot-worker" title={[workerName, harness].filter(Boolean).join(" · ")}>
                {executorKind && harness && (
                  <span className="worker-harness-pill-icon" data-kind={executorKind} role="img" aria-label={harness}>
                    <HarnessGlyph kind={executorKind} />
                  </span>
                )}
                {row.task.claimedWorkerId && <WorkerMark id={row.task.claimedWorkerId} label={model.worker.label} osFamily={model.worker.osFamily} />}
                <span className="truncate">{workerName || (searching ? "" : "—")}</span>
              </span>}
              {(!searching || progress) && <span className="list-panel-slot-steps" title={model.progress.ariaText}>
                {model.progress.knownSteps > 0 ? <>
                  <i className={`list-step-bar${(model.status === "finished" || (model.status === "idle" && model.progress.knownSteps > 0 && model.progress.completedSteps === model.progress.knownSteps)) ? " list-step-bar-done" : ""}`} aria-hidden><b style={{ width: `${Math.min(100, model.progress.completedSteps / model.progress.knownSteps * 100)}%` }} /></i>
                  <span>{progress}</span>
                </> : "—"}
                {progress && <span className="visually-hidden"> steps</span>}
              </span>}
              {(!searching ? hasPr : !!linked) && <span className="list-panel-pr" data-empty={!linked || undefined}>{linked ? <a href={linked.url} title={linked.fullLabel}
                aria-label={`Open PR ${linked.fullLabel}`} target="_blank" rel="noopener noreferrer"
                onClick={event => event.stopPropagation()}>{linked.shortLabel.replace(/^PR /, "")}</a> : "—"}</span>}
              {!searching && <span className="list-panel-slot-duration">{active ? formatDuration(0, active) : model.activeTime}</span>}
            </>}
            <span className="list-panel-slot-time">{model.relativeTime}</span>
            {onOpenDetail ? (
              <button
                type="button"
                className="list-panel-detail-btn"
                title="Open Task detail (Enter)"
                aria-label={`Open detail for ${row.title}`}
                onClick={(event) => {
                  event.stopPropagation();
                  setFocusedTaskId(key);
                  activateTask(key, true);
                }}
              >
                <ArrowUpRight size={13} strokeWidth={1.75} aria-hidden="true" />
              </button>
            ) : null}
          </span>
        </div>
      </li>
    );
  };

  return (
    <Dialog
      instant
      className="workspace-list-panel top-[var(--finder-top)] mb-auto mt-0"
      label="Task list"
      onClose={onClose}
      returnFocus={returnFocusRef}
      initialFocus={saved && !restoreHit.current && !saved.inSearch && activeTaskId ? rowRef : searchInputRef}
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
          {(!kind || kind === "task") && archiveToggle && <ArchiveToggle {...archiveToggle} count={archivedCount} />}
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

      {!kind && filterActive && filterLabel && (
        <div className="list-panel-scope" onKeyDown={clearOnEscape}>
          <span className="truncate" title={filterLabel}>{filterLabel}</span>
          {contextRows > 0 && <span className="list-context-count">+{contextRows} {contextRows === 1 ? "parent" : "parents"}</span>}
          <button type="button" className="list-panel-scope-clear" onClick={() => {
            onClearFilters();
            searchInputRef.current?.focus({ preventScroll: true });
          }}>Clear filters</button>
        </div>
      )}
      {!kind && focusWorkerName ? (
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
            aria-controls={treeId}
            aria-activedescendant={activeDescendantId}
            className="list-panel-search-input"
            placeholder="Task, @handle, ID, result, chat, document…"
            aria-label="Search tasks and Hub content"
            value={query}
            onChange={event => {
              const value = event.target.value;
              restoreHit.current = false;
              if (!value.trim()) setKind(undefined);
              setQuery(value);
            }}
          />
        </label>
        {visibleRows.length > 6 && resultItems.length > 0 && <Button size="sm" variant="ghost" onClick={() => highlight(visibleRows.length, true)}>
          Jump to Hub
        </Button>}
      </div>

      {searching && searchSession?.clientRef.current && <div className="finder-kinds" role="group" aria-label="Search scope" onKeyDown={clearOnEscape}>
        {HUB_KINDS.map(([value, label]) => <Button key={label} size="sm" variant="ghost"
          aria-pressed={kind === value} onClick={() => {
            restoreHit.current = false;
            setFocusedTaskId(activeTaskId ?? focused);
            setKind(value);
            if (bodyRef.current) bodyRef.current.scrollTop = 0;
            searchInputRef.current?.focus({ preventScroll: true });
          }}>{label}</Button>)}
      </div>}

      <div className="list-panel-body" ref={attachBody} onKeyDown={clearOnEscape}>
        {visibleRows.length > 0 && !searching && <div className="list-panel-col-head" aria-hidden="true">
          <span>Title</span>
          <span className="list-panel-col-head-meta">
            <span>Status</span>
            <span className="list-panel-slot-worker">Worker</span>
            <span className="list-panel-slot-steps">Steps</span>
            {hasPr && <span className="list-panel-pr">PR</span>}
            <span className="list-panel-slot-duration" title="Measured execution time across rounds">Active</span>
            <span className="list-panel-slot-time">Updated</span>
            <span className="list-panel-slot-action" />
          </span>
        </div>}

        {ids.length === 0 ? (
          <div className="list-panel-empty">
            {searching && <SearchTrail />}
            <p role="status">{status ?? (searching ? "No matching tasks" : "No tasks in this view")}</p>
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
            {visibleRows.map(row => renderTaskRow(row))}
            {status && <li role="none" className="finder-section"><span role="status">{status}</span></li>}
            {hits.length === 20 && <li role="none" className="finder-section">Showing matches from the top 20 Hub results</li>}
            {resultItems.map(item => item.hit.kind === "task" && item.row
              ? renderTaskRow(item.row, true)
              : <li key={item.key} role="none">
                <div id={`${treeId}-row-${item.key}`} role="treeitem" aria-selected={activeTaskId === item.key}
                  className="finder-hit" tabIndex={activeTaskId === item.key ? 0 : -1}
                  onFocus={() => setFocusedTaskId(item.key)} onClick={() => activateTask(item.key, true)}>
                  <SearchHit hit={item.hit} />
                </div>
              </li>)}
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
            <span>Locate on canvas</span>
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
