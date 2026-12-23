import { Button, IconButton } from "../../shared/ui/Button";
import { InspectorTiming } from "./InspectorTiming";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ArrowDownToLine, ArrowUpToLine, ArrowLeft, Activity, ChevronsDownUp, ChevronsUpDown, ChevronRight, File, Search, Terminal, X } from "lucide-react";

import type { ActivityItem, RoundSummary, TaskRecord } from "../../api/types";
import { formatDurationMs } from "../../format";
import { activityDurationMs, activityDurationReferences } from "../../model/activityTiming";
import { isTaskTerminal } from "../../model/taskState";
import type { ActivityFilter } from "../../model/activityFilters";
import { SearchTrail } from "../TrailAnt";
import { SelectionLine } from "../../shared/ui/SelectionLine";
import { toggleIn } from "../../shared/toggleIn";
import { useActivityUiCache } from "../../state/ActivityUiCacheContext";
import type { TaskActivityState } from "../../state/useTaskActivity";
import { useActivityScroll } from "./useActivityScroll";
import { ActivityRounds, type TimelineEntry } from "./activity/ActivityRounds";
import { ActivityDuration, ActivityIcon, ActivityStamp } from "./activity/rowParts";
import { ActivityRow, isExpandable } from "./ActivityRow";
import { ActivitySpark } from "./ActivitySpark";
import {
  ACTIVITY_FILTERS,
  batchPreview,
  toolCategory,
  isMessagePlaceholder,
  isMetadataOnlyReasoning,
  matchesFilter,
  matchesSearch,
  reasoningGroupMeta,
  reportedError,
} from "./activityFacts";

function completeDuration(items: readonly ActivityItem[]): number | null {
  const durations = items.map(activityDurationMs);
  return durations.every((value): value is number => value != null)
    ? durations.reduce((sum, value) => sum + value, 0)
    : null;
}

function ToolGroupSummary({ items, name, durationReferenceMs }: {
  items: ActivityItem[];
  name: "read" | "shell";
  durationReferenceMs?: number;
}) {
  const first = items[0];
  const summary = batchPreview(items, name);
  const durationMs = completeDuration(items);
  return <summary className="log-line tool-batch">
    <ActivityStamp timestampMs={first.timestampMs} receivedAtMs={first.receivedAtMs} seq={first.seq} round={first.roundNumber} />
    <ActivityIcon kind="toolCall" label={name === "read" ? "Read" : "Shell"} glyph={name === "read" ? File : Terminal} />
    <span className="log-summary">
      <span className="batch-count">{name === "read" ? `Read ${items.length} files` : `Ran ${items.length} commands`}</span>
      {summary && <span className="batch-preview" title={summary}>{summary}</span>}
    </span>
    <ActivityDuration ms={durationMs} referenceMs={durationReferenceMs} />
    <ChevronRight size={13} className="log-chevron" aria-hidden />
  </summary>;
}

function reasoningGroupSummary(items: readonly ActivityItem[]): string {
  const duration = completeDuration(items);
  const durationText = formatDurationMs(duration);
  const meta = reasoningGroupMeta(items).filter(part => part !== durationText);
  const summary = `${items.length} reasoning steps · no summary supplied`;
  return meta.length > 0 ? `${summary} · ${meta.join(" · ")}` : summary;
}

function ReasoningGroupSummary({ items, durationReferenceMs }: {
  items: readonly ActivityItem[];
  durationReferenceMs?: number;
}) {
  const durationMs = completeDuration(items);
  return <summary className="log-line">
    <ActivityStamp
      timestampMs={items[0].timestampMs}
      receivedAtMs={items[0].receivedAtMs}
      seq={items[0].seq}
      round={items[0].roundNumber}
    />
    <ActivityIcon kind="reasoning" label="Reasoning" />
    <span className="log-summary">{reasoningGroupSummary(items)}</span>
    <ActivityDuration ms={durationMs} referenceMs={durationReferenceMs} />
    <ChevronRight size={13} className="log-chevron" aria-hidden />
  </summary>;
}

// A native turn is not a Myrlet Round. Fold only plain, adjacent markers
// from one known source. Keep stops, retries, gaps and uncertain origins visible.
function plainTurn(item: ActivityItem, phase: "start" | "end") {
  return item.kind === "lifecycle" && item.data.scope === "turn" && item.data.phase === phase &&
    item.data.stopReason == null && !item.data.aborted && !item.data.willRetry;
}

export interface ActivityTabViewProps {
  readonly task: TaskRecord;
  readonly activity: TaskActivityState;
  readonly rounds?: readonly RoundSummary[];
  /** Existing clipboard feedback: label and the complete text to copy. */
  readonly onCopyText: (label: string, text: string) => void;
  readonly onOpenWide?: (seq: number | null) => void;
  readonly initialFilter?: ActivityFilter;
  readonly focusSeq?: number | null;
  /** When set, the timeline is one Round's page and never claims a Task-wide total. */
  readonly round?: number | null;
  /**
   * Mark items whose reported `parentSeq` is visible above them as native
   * children of that parent. Grouping is presentation only: seq order, counts,
   * cursors and expansion are unchanged.
   */
  readonly groupNative?: boolean;
}

export function ActivityTabView(props: ActivityTabViewProps) {
  return <ActivityTimeline key={`${props.task.id}/${props.round ?? "task"}`} {...props} />;
}

function ActivityTimeline({
  task,
  activity,
  rounds = [],
  onCopyText,
  onOpenWide,
  focusSeq = null,
  initialFilter,
  round = null,
  groupNative = false,
}: ActivityTabViewProps) {
  const roundScoped = round !== null;
  // Pages and cursors are Task-wide. Scope before grouping, searching or counting.
  const items = useMemo(() => round == null ? activity.items : activity.items.filter(item => item.roundNumber === round),
    [activity.items, round]);
  const hasTimeline = items.length > 0 || (!roundScoped && task.activityCount > 0);
  /*
   * A captured timeline that is not read yet is pending on the first paint too:
   * `activityCount` already proves items exist, so an opened tab states that it
   * is loading instead of claiming it has nothing.
   */
  const pending = activity.loading || (activity.items.length === 0 && activity.awaitingFirstPage);
  const visibleItems = useMemo(
    () => items.filter((item) => !isMessagePlaceholder(item)),
    [items],
  );
  const durationReferences = useMemo(
    () => activityDurationReferences(visibleItems, rounds),
    [visibleItems, rounds],
  );
  const displayActivity = useMemo(
    () => ({ ...activity, items: visibleItems }),
    [activity, visibleItems],
  );
  const uiCache = useActivityUiCache();
  // A Round's log is embedded below its report. Never restore the live Task tail into that reader.
  const viewKey = roundScoped ? `${task.id}/round/${round}` : task.id;
  const cachedUi = uiCache.read(viewKey);
  const openBySeq = useRef(cachedUi?.openBySeq ?? new Map<number, boolean>());
  const [expanded, setExpanded] = useState<ReadonlySet<number>>(() => cachedUi?.expanded ?? new Set());
  const [filter, setFilter] = useState<ActivityFilter>(initialFilter ?? (focusSeq != null ? "all" : cachedUi?.filter ?? (roundScoped ? "all" : "key")));
  const [query, setQuery] = useState(initialFilter ? "" : (cachedUi?.query ?? ""));
  // The compact toolbar shows a search icon; the full-width field opens on demand.
  const [searchOpen, setSearchOpen] = useState(() => query.trim() !== "");
  const searchField = useRef<HTMLInputElement>(null);
  const focusSearch = useRef(false);
  const searchTriggerRef = useRef<HTMLButtonElement | null>(null);
  const [continueSearch, setContinueSearch] = useState(false);
  const {
    listRef,
    sentinelRef,
    controlsRef,
    following,
    beforeBulkToggle,
    beforeRowToggle,
    revealEvent,
    locateEvent,
    pauseFollow,
    toggleSection,
    beforeFilter,
    offscreenNewCount,
    goToBottom,
    goToTop,
  } = useActivityScroll(viewKey, displayActivity, focusSeq, uiCache, filter, query, roundScoped);
  const [errorOrigin, setErrorOrigin] = useState<{ seq: number; query: string; searchOpen: boolean } | null>(null);
  const [located, setLocated] = useState<number | null>(null);
  function jumpToLatest() {
    setLocated(null);
    const last = shownItems.at(-1);
    if (last) revealRow(last.seq);
    goToBottom();
  }
  const appliedFocusRef = useRef<number | null>(null);

  // A restored query must leave keyboard focus on the workbench tab.
  useLayoutEffect(() => {
    if (!focusSearch.current) return;
    focusSearch.current = false;
    const target = searchOpen ? searchField.current : searchTriggerRef.current;
    target?.focus({ preventScroll: true });
  }, [searchOpen]);

  const closeSearch = useCallback(() => {
    if (query) beforeFilter();
    setQuery("");
    setContinueSearch(false);
    focusSearch.current = true;
    setSearchOpen(false);
  }, [query, beforeFilter]);

  const prefersReducedMotion = (): boolean =>
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches;

  useEffect(() => {
    uiCache.write(viewKey, { ...uiCache.read(viewKey), filter, query, expanded, openBySeq: openBySeq.current });
  }, [expanded, filter, query, viewKey, uiCache]);

  const toggle = useCallback(
    (seq: number) => {
      beforeRowToggle(seq);
      setExpanded((current) => toggleIn(current, seq));
    },
    [beforeRowToggle],
  );

  const trimmedQuery = query.trim();
  // Search once across the loaded events. Counts and rows always use the same
  // matches, even if the selected category contains none of them.
  const matches = useMemo(() => {
    const all = trimmedQuery ? visibleItems.filter(item => matchesSearch(item, trimmedQuery)) : visibleItems;
    return {
      all,
      key: all.filter(item => matchesFilter(item, "key")),
      edits: all.filter(item => matchesFilter(item, "edits")),
      errors: all.filter(reportedError),
    };
  }, [visibleItems, trimmedQuery]);
  const shownItems = matches[filter];
  function selectFilter(next: ActivityFilter) {
    if (next === filter) return;
    // First visit reveals the first matching error. Subsequent visits use the
    // same per-filter reading position as the other Activity views.
    const firstError = next === "errors" && (trimmedQuery || uiCache.read(viewKey)?.positions?.errors == null)
      ? matches.errors[0] : undefined;
    beforeFilter();
    setErrorOrigin(null);
    setLocated(firstError?.seq ?? null);
    if (firstError) setToolTarget({ seq: firstError.seq });
    setFilter(next);
  }
  // Group only complete, observed native turn spans. A missing boundary, a second
  // start, or conflicting native IDs leaves those rows directly under the Round.
  const nativeChildren = useMemo(() => {
    const children = new Set<number>();
    if (!groupNative) return children;
    const visible = new Set(shownItems.map((item) => item.seq));
    let start: ActivityItem | null = null;
    let entries: number[] = [];
    for (const item of items) {
      if (item.parentSeq != null && item.parentSeq < item.seq && visible.has(item.parentSeq)) children.add(item.seq);
      if (item.kind === "lifecycle" && item.data.scope === "turn") {
        if (item.data.phase === "start") {
          start = item;
        } else {
          if (start && visible.has(start.seq) && visible.has(item.seq) &&
              (start.sourceId == null || item.sourceId == null || start.sourceId === item.sourceId)) {
            for (const seq of entries) children.add(seq);
          }
          start = null;
        }
        entries = [];
      } else if (start !== null) entries.push(item.seq);
    }
    return children;
  }, [items, groupNative, shownItems]);

  const revealRow = useCallback((seq: number) => {
    const row = listRef.current?.querySelector<HTMLElement>(`[data-seq="${seq}"]`);
    for (const selector of [".activity-round", ".activity-disclosure"]) {
      const group = row?.closest<HTMLDetailsElement>(selector);
      if (group) group.open = true;
    }
    return row;
  }, [listRef]);

  const [toolTarget, setToolTarget] = useState<{ seq: number } | null>(null);
  const showContext = useCallback((seq: number): void => {
    if (filter === "errors") {
      const source = matches.errors.find(item => item.seq === seq) ?? matches.errors[0];
      if (source) setErrorOrigin({ seq: source.seq, query, searchOpen });
    }
    pauseFollow();
    setContinueSearch(false);
    setSearchOpen(false);
    setLocated(seq);
    setFilter("all");
    setQuery("");
    setToolTarget({ seq });
  }, [filter, query, searchOpen, pauseFollow, matches.errors]);

  function returnToErrors() {
    if (!errorOrigin) return;
    pauseFollow();
    setFilter("errors");
    setSearchOpen(errorOrigin.searchOpen);
    setQuery(errorOrigin.query);
    setLocated(errorOrigin.seq);
    setToolTarget({ seq: errorOrigin.seq });
    setErrorOrigin(null);
  }

  useLayoutEffect(() => {
    if (!toolTarget) return;
    const row = revealRow(toolTarget.seq);
    if (row) {
      row.querySelector<HTMLElement>(":scope > .log-line")?.focus({ preventScroll: true });
      locateEvent(row, prefersReducedMotion());
    } else {
      // A corrected event may no longer match the original search.
      controlsRef.current?.querySelector<HTMLElement>('[data-filter][aria-pressed="true"]')?.focus({ preventScroll: true });
      setLocated(null);
    }
    setToolTarget(null);
  }, [toolTarget, revealRow, locateEvent, controlsRef]);

  useEffect(() => {
    if (
      !continueSearch ||
      trimmedQuery === "" ||
      activity.error !== null ||
      activity.loading ||
      activity.loadingMore ||
      !activity.hasMore ||
      shownItems.length > 0
    ) {
      return;
    }
    void activity.loadMore();
  }, [activity, continueSearch, shownItems.length, trimmedQuery]);

  useEffect(() => {
    if (continueSearch && (trimmedQuery === "" || shownItems.length > 0 || !activity.hasMore)) {
      setContinueSearch(false);
    }
  }, [activity.hasMore, continueSearch, shownItems.length, trimmedQuery]);

  // Auto-page forward when a caller focuses a tail seq
  // that has not been loaded yet, stopping as soon as it arrives or no more pages exist.
  useEffect(() => {
    if (
      focusSeq === null ||
      activity.error !== null ||
      activity.loading ||
      activity.loadingMore ||
      !activity.hasMore ||
      activity.items.length === 0 ||
      activity.items.some((item) => item.seq === focusSeq)
    ) {
      return;
    }
    void activity.loadMore();
  }, [activity, focusSeq]);

  useEffect(() => {
    if (focusSeq === null) {
      appliedFocusRef.current = null;
      return;
    }
    if (!activity.items.some((item) => item.seq === focusSeq)) return;
    // The first read or "load more" that delivers the target expands it once.
    // Later Activity refreshes replace `items` but must not toggle the row
    // closed, and must not scroll the reader back while it is reading.
    if (appliedFocusRef.current === focusSeq) return;
    appliedFocusRef.current = focusSeq;
    setExpanded((current) => (current.has(focusSeq) ? current : new Set([...current, focusSeq])));
    const scrollToTarget = (): void => {
      revealRow(focusSeq)
        ?.scrollIntoView({ block: "center", behavior: prefersReducedMotion() ? "auto" : "smooth" });
    };
    const frame = window.requestAnimationFrame(() => {
      window.requestAnimationFrame(scrollToTarget);
    });
    const timer = window.setTimeout(scrollToTarget, 140);
    return () => {
      window.cancelAnimationFrame(frame);
      window.clearTimeout(timer);
    };
  }, [activity.items, focusSeq, revealRow]);

  /* Collapse repeated successful reads and shell calls, metadata-only reasoning and routine turn boundaries.
     Nonempty reasoning keeps its own row, and an intervening action, message, or
     nonempty block ends the group. */
  const timelineEntries = useMemo(() => {
    const out: TimelineEntry[] = [];
    for (const [index, item] of shownItems.entries()) {
      const previous = shownItems[index - 1];
      const sourceChanged = index > 0 && (previous.roundNumber ?? null) !== (item.roundNumber ?? null);
      if (!trimmedQuery && !groupNative && !sourceChanged && previous && item.roundNumber != null &&
          item.seq === previous.seq + 1 && plainTurn(previous, "end") && plainTurn(item, "start") &&
          focusSeq !== previous.seq && focusSeq !== item.seq) {
        out[out.length - 1] = { kind: "turnBoundary", items: [previous, item] };
        continue;
      }
      if (!trimmedQuery && !sourceChanged && previous && previous.kind === "toolCall" && item.kind === "toolCall" &&
          previous.data.name.toLowerCase() === item.data.name.toLowerCase() && previous.parentSeq === item.parentSeq &&
          !reportedError(previous) && !reportedError(item) && previous.data.status === "completed" && item.data.status === "completed") {
        const name = toolCategory(item.data);
        const last = out.at(-1);
        if ((name === "read" || name === "shell") && toolCategory(previous.data) === name && last) {
          // Keep an extended exploration legible without expanding hundreds of tool rows.
          if (filter === "key" && last.kind === name && last.items.length >= 20) {
            out.push({ kind: "single", item });
          } else if (last.kind === name) last.items.push(item);
          else out[out.length - 1] = { kind: name, items: [previous, item] };
          continue;
        }
      }
      if (!sourceChanged && isMetadataOnlyReasoning(item)) {
        const last = out[out.length - 1];
        if (last?.kind === "reasoningGroup") {
          last.items.push(item);
          continue;
        }
        if (last?.kind === "single" && isMetadataOnlyReasoning(last.item)) {
          out[out.length - 1] = { kind: "reasoningGroup", items: [last.item, item] };
          continue;
        }
      }
      out.push({ kind: "single", item });
    }
    return out;
  }, [shownItems, trimmedQuery, groupNative, focusSeq, filter]);

  const expandable = useMemo(() => shownItems.filter(isExpandable), [shownItems]);
  const [groupOpen, setGroupOpen] = useState(false);
  useLayoutEffect(() => {
    setGroupOpen(!!listRef.current?.querySelector(".activity-disclosure[open]"));
  }, [timelineEntries, listRef]);
  const hasGroups = timelineEntries.some(entry => entry.kind !== "single");
  const collapse = expandable.some(item => expanded.has(item.seq)) || (groupOpen && hasGroups);
  const bulkLabel = collapse ? "Collapse all" : "Expand all";
  function toggleAll() {
    beforeBulkToggle();
    setGroupOpen(!collapse && hasGroups);
    setExpanded(current => {
      const next = new Set(current);
      for (const { seq } of expandable) {
        if (collapse) next.delete(seq);
        else next.add(seq);
      }
      return next;
    });
    listRef.current?.querySelectorAll<HTMLDetailsElement>(".activity-disclosure, .activity-round").forEach((group) => {
      group.open = !collapse;
    });
  }
  function jump(seq: number, dragging = false) {
    setLocated(seq);
    const row = revealRow(seq);
    // Returning to the last event may not move the viewport, so no scroll event
    // would re-enable following. Do not equate a partial page with the live end.
    if (!activity.hasMore && seq === shownItems.at(-1)?.seq) {
      goToBottom();
      return;
    }
    pauseFollow();
    if (row) revealEvent(row, collapse, dragging || prefersReducedMotion());
  }
  const complete = !activity.hasMore && (roundScoped || activity.items.length === task.activityCount);
  const displayTotal = complete ? visibleItems.length : task.activityCount;
  const onlyPlaceholdersLoaded = items.length > 0 && visibleItems.length === 0;
  const showTotal = !roundScoped && complete && filter === "all" && !trimmedQuery;
  return (
    <section className="detail-section detail-section-inline log-stream" data-pinned={following || undefined}>
      <div ref={controlsRef} className="activity-controls activity-controls-unified"
        hidden={(!hasTimeline || onlyPlaceholdersLoaded) && !searchOpen && !activity.hasMore}>
        {!roundScoped && <InspectorTiming task={task} rounds={rounds} items={visibleItems} located={located} onLocate={seq => {
          setExpanded(current => current.has(seq) ? current : new Set([...current, seq]));
          showContext(seq);
        }} />}
        <div className="log-controls">
          <div className="log-filters" role="group" aria-label="Filter Activity">
            <SelectionLine value={filter} />
            {ACTIVITY_FILTERS.map((entry) => (
              <button
                key={entry.id}
                type="button"
                aria-pressed={filter === entry.id}
                data-filter={entry.id}
                onClick={() => selectFilter(entry.id)}
              >
                {entry.label}
                {entry.id !== "key" && (
                  <span className="tabular" data-zero={!matches[entry.id].length || undefined}> {matches[entry.id].length}</span>
                )}
                {entry.id === "all" && trimmedQuery && searchOpen && !roundScoped && (
                  <span className="tabular activity-search-total">{trimmedQuery ? "/" : " "}{displayTotal}</span>
                )}
              </button>
            ))}
          </div>
          <span className="activity-scope text-muted tabular">
            {roundScoped ? `Round ${round}` : "All rounds"}
            {!complete && ` · ${visibleItems.length} loaded`}
          </span>
          <span
            className="activity-count tabular"
            data-redundant={(!roundScoped && complete) || undefined}
            title={
              roundScoped
                ? `Loaded ${visibleItems.length} entries from Round ${round}`
                : `Loaded ${visibleItems.length} of ${displayTotal}`
            }
          >
            {roundScoped
              ? <>{shownItems.length} {shownItems.length === 1 ? "event" : "events"}<span className="visually-hidden"> in Round {round}</span></>
              : showTotal ? `${shownItems.length} ${shownItems.length === 1 ? "event" : "events"}`
              : following && activity.hasMore
                ? `Loading ${visibleItems.length}/${displayTotal}`
                : `${shownItems.length}/${displayTotal}`}
          </span>
          <div className="activity-toolbar-utilities">
            {errorOrigin && (
              <button type="button" className="bench-copy" onClick={returnToErrors}>
                <ArrowLeft size={14} aria-hidden />Back to errors
              </button>
            )}
            {!searchOpen && (
              <button
                ref={searchTriggerRef}
                className="bench-copy"
                aria-label="Search Activity"
                title="Search Activity"
                onClick={() => {
                  setErrorOrigin(null);
                  focusSearch.current = true;
                  setSearchOpen(true);
                }}
              >
                <Search size={13} />
                <span>Search</span>
              </button>
            )}
            {shownItems.length > 0 && (
              <>
                <IconButton title="Top" label="Top" onClick={() => { setLocated(null); goToTop(); }}>
                  <ArrowUpToLine size={14} />
                </IconButton>
                <IconButton title={following && task.status === "running" ? "Following latest" : "Jump to latest"}
                  data-following={(following && task.status === "running") || undefined} label="Bottom" onClick={jumpToLatest}>
                  <ArrowDownToLine size={14} />
                </IconButton>
              </>
            )}
            {(expandable.length > 0 || hasGroups) && (
              <IconButton className="activity-expand-action"
                label={bulkLabel} title={bulkLabel} onClick={toggleAll}>
                {collapse ? <ChevronsDownUp size={15} aria-hidden /> : <ChevronsUpDown size={15} aria-hidden />}
              </IconButton>
            )}
          </div>
        </div>
        {searchOpen ? (
          <label className="activity-search activity-search-full">
            <Search size={13} strokeWidth={1.75} aria-hidden="true" />
            <input
              ref={searchField}
              type="search"
              className="activity-search-input"
              placeholder="Search Activity…"
              aria-label="Search Activity"
              value={query}
              onChange={(event) => {
                beforeFilter();
                setLocated(null);
                setQuery(event.target.value);
                setContinueSearch(false);
              }}
              onKeyDown={(event) => {
                if (event.key !== "Escape" || event.nativeEvent.isComposing) return;
                event.preventDefault();
                event.stopPropagation();
                if (query !== "") {
                  beforeFilter();
                  setQuery("");
                  setContinueSearch(false);
                } else {
                  closeSearch();
                }
              }}
            />
            <button
              type="button"
              className="activity-search-close"
              aria-label="Close search"
              title="Close search"
              onClick={closeSearch}
            >
              <X size={12} strokeWidth={1.75} aria-hidden="true" />
            </button>
          </label>
        ) : null}
        {shownItems.length > 1 && <ActivitySpark items={shownItems} listRef={listRef} onJump={jump} />}
      </div>
      {activity.error ? (
        <div className="alert alert-error" role="alert">
          <span>{activity.error}</span>
          <Button
            size="sm"
            onClick={() => {
              void activity.retry();
            }}
          >
            Retry
          </Button>
        </div>
      ) : null}

      {items.length === 0 ? (
        activity.error ? null : (
          <div className="activity-empty" role="status">
            <Activity size={20} aria-hidden="true" />
            <p>
              {pending || activity.loadingMore
                ? "Loading Activity…"
                : roundScoped
                  ? activity.hasMore ? `No activity for Round ${round} in loaded records.` : `No activity attributed to Round ${round}.`
                  : hasTimeline ? "Activity is not loaded yet."
                  : isTaskTerminal(task) ? "No Activity captured." : "No Activity captured yet."}
            </p>
          </div>
        )
      ) : (
        <>
          {shownItems.length === 0 ? (
            onlyPlaceholdersLoaded && !trimmedQuery ? (
              <div className="activity-empty" role="status">
                <Activity size={20} aria-hidden="true" />
                <p>
                  {activity.hasMore
                    ? "Loading Activity…"
                    : isTaskTerminal(task) ? "No Activity captured." : "No Activity captured yet."}
                </p>
              </div>
            ) : (
              <div className="activity-empty" role="status">
                {trimmedQuery ? <SearchTrail /> : <Search size={20} aria-hidden="true" />}
                {trimmedQuery && matches.all.length > 0 ? (
                  <>
                    <p>{`No matching ${filter}${complete ? "" : " in loaded events"}.`}</p>
                    <Button size="sm" onClick={() => {
                      selectFilter("all");
                      searchField.current?.focus({ preventScroll: true });
                    }}>
                      Show {matches.all.length} {matches.all.length === 1 ? "match" : "matches"}
                    </Button>
                  </>
                ) : (
                  <p>
                    {trimmedQuery
                      ? `No match in ${visibleItems.length} ${complete ? "" : "loaded "}${visibleItems.length === 1 ? "entry" : "entries"}.`
                      : `No ${filter === "errors" ? "reported errors" : filter === "edits" ? "edits" : "key milestones"}${complete ? "" : " in loaded events"}.`}
                  </p>
                )}
              </div>
            )
          ) : (
            <ul ref={listRef} className="activity-list" aria-label="Harness Activity timeline">
              <ActivityRounds entries={timelineEntries} rounds={rounds} latest={roundScoped ? null : task.rounds.observed}
                filtered={filter !== "all" || !!trimmedQuery} openBySeq={openBySeq.current} toggleSection={toggleSection}>
                {entry => entry.kind === "single" ? (
                  <ActivityRow
                    key={entry.item.seq}
                    item={entry.item}
                    nativeChild={nativeChildren.has(entry.item.seq)}
                    expanded={expanded.has(entry.item.seq)}
                    located={located === entry.item.seq}
                    onToggle={toggle}
                    onCopyText={onCopyText}
                    onShowContext={filter === "errors" ? showContext : undefined}
                    onOpenWide={onOpenWide}
                    durationReferenceMs={durationReferences.get(entry.item.seq)}
                  />
                ) : (
                  <li
                    key={`${entry.kind}-${entry.items[0].seq}`}
                    className={`activity-row ${entry.kind === "turnBoundary" ? "activity-turn-group" : "activity-reasoning-group"}`}
                    data-kind={entry.items[0].kind}
                    data-source-round={entry.items[0].roundNumber}
                  >
                    <details className="activity-disclosure" onToggle={() => {
                      setGroupOpen(!!listRef.current?.querySelector(".activity-disclosure[open]"));
                    }}>
                      {entry.kind === "turnBoundary" ? (
                        <summary className="turn-boundary" title="Turn end and start"
                          aria-label={`Round ${entry.items[0].roundNumber} · Turn end and start · #${entry.items[0].seq}–${entry.items[1].seq}`}>
                          <ChevronRight size={12} className="log-chevron" aria-hidden />
                        </summary>
                      ) : entry.kind === "read" || entry.kind === "shell" ? (
                        <ToolGroupSummary items={entry.items} name={entry.kind}
                          durationReferenceMs={durationReferences.get(entry.items[0].seq)} />
                      ) : <ReasoningGroupSummary items={entry.items}
                        durationReferenceMs={durationReferences.get(entry.items[0].seq)} />}
                      <ul className="activity-children">
                        {entry.items.map((item) => (
                          <ActivityRow
                            key={item.seq}
                            item={item}
                            nativeChild={nativeChildren.has(item.seq)}
                            expanded={expanded.has(item.seq)}
                            located={located === item.seq}
                            onToggle={toggle}
                            onCopyText={onCopyText}
                            onShowContext={filter === "errors" ? showContext : undefined}
                            onOpenWide={onOpenWide}
                            durationReferenceMs={durationReferences.get(item.seq)}
                          />
                        ))}
                      </ul>
                    </details>
                  </li>
                )}
              </ActivityRounds>
            </ul>
          )}
          {trimmedQuery !== "" && shownItems.length === 0 && activity.hasMore ? (
            <Button
              size="sm"
              aria-busy={activity.loadingMore || continueSearch ? "true" : undefined}
              disabled={activity.loadingMore || continueSearch}
              onClick={() => setContinueSearch(true)}
            >
              {activity.loadingMore || continueSearch ? "Continuing search…" : "Search more records"}
            </Button>
          ) : null}
        </>
      )}

      {activity.hasMore ? (
        <div ref={sentinelRef} className="activity-load-sentinel">
          <Button
            size="sm" className="activity-more"
            aria-busy={activity.loadingMore ? "true" : undefined}
            disabled={activity.loadingMore}
            onClick={() => {
              void activity.loadMore();
            }}
          >
            {activity.loadingMore ? "Loading…" : "Load more records"}
          </Button>
        </div>
      ) : null}
      {task.status === "running" && task.run?.endedAtMs == null && !following && offscreenNewCount > 0 && (
        <div className="activity-live-anchor">
          <button type="button" className="jump-live" onClick={jumpToLatest}>
            <ArrowDownToLine size={13} aria-hidden /> Jump to live · {offscreenNewCount}
          </button>
        </div>
      )}
    </section>
  );
}
