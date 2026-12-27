import { Button, IconButton } from "../../shared/ui/Button";
import { ToolDurations } from "./ToolDurations";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from "react";
import { ArrowDownToLine, ArrowUpToLine, ArrowLeft, Activity, BarChart2, ChevronsDownUp, ChevronsUpDown, ChevronRight, Search, X } from "lucide-react";

import type { HubClient } from "../../api/client";
import type { RoundSummary, TaskRecord } from "../../api/types";
import { activityDurationReferences } from "../../model/activityTiming";
import { isTaskTerminal } from "../../model/taskState";
import type { ActivityFilter } from "../../model/activityFilters";
import { SearchTrail } from "../TrailAnt";
import { toggleIn } from "../../shared/toggleIn";
import { useActivityUiCache } from "../../state/ActivityUiCacheContext";
import type { TaskActivityState } from "../../state/useTaskActivity";
import { useActivityScroll } from "./useActivityScroll";
import { ActivityRounds, RoundInlineSummary } from "./activity/ActivityRounds";
import { ActivityWaterfall } from "./activity/ActivityWaterfall";
import { ReasoningGroupSummary, ToolGroupSummary } from "./activity/activityGroups";
import { buildTimelineEntries, computeNativeChildren } from "./activity/activityTimelineModel";
import { ActivityRow, isExpandable } from "./ActivityRow";
import {
  ACTIVITY_FILTERS,
  isMessagePlaceholder,
  matchesFilter,
  matchesSearch,
  reportedError,
} from "./activityFacts";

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
  readonly roundBar?: ReactNode;
  readonly clientRef?: RefObject<HubClient | null>;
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
  roundBar,
  clientRef,
  groupNative = false,
}: ActivityTabViewProps) {
  const roundScoped = round !== null;
  const [summaryOpen, setSummaryOpen] = useState(false);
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
  const [roundOpenBySeq, setRoundOpenBySeq] = useState<ReadonlyMap<number, boolean>>(
    () => new Map(cachedUi?.openBySeq),
  );
  const [openDisclosures, setOpenDisclosures] = useState<ReadonlySet<number>>(() => new Set());
  const [expanded, setExpanded] = useState<ReadonlySet<number>>(() => cachedUi?.expanded ?? new Set());
  const [filter, setFilter] = useState<ActivityFilter>(initialFilter ?? (focusSeq != null ? "all" : cachedUi?.filter ?? (roundScoped ? "all" : "key")));
  const [query, setQuery] = useState(initialFilter ? "" : (cachedUi?.query ?? ""));
  const [viewMode, setViewMode] = useState<"stream" | "waterfall">("stream");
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
    uiCache.write(viewKey, { ...uiCache.read(viewKey), filter, query, expanded, openBySeq: new Map(roundOpenBySeq) });
  }, [expanded, filter, query, viewKey, uiCache, roundOpenBySeq]);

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
      tools: all.filter(item => matchesFilter(item, "tools")),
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
  const nativeChildren = useMemo(
    () => computeNativeChildren(items, shownItems, groupNative),
    [items, groupNative, shownItems],
  );

  const handleToggleRound = useCallback((firstSeq: number, open: boolean) => {
    setRoundOpenBySeq(current => {
      if (current.get(firstSeq) === open) return current;
      const next = new Map(current);
      next.set(firstSeq, open);
      return next;
    });
  }, []);

  const revealRow = useCallback((seq: number) => {
    // Open any React-controlled disclosure or round section containing `seq`.
    const row = listRef.current?.querySelector<HTMLElement>(`[data-seq="${seq}"]`);
    const disclosureKey = row?.closest<HTMLElement>("[data-disclosure-seq]")?.dataset.disclosureSeq;
    if (disclosureKey != null) {
      const keyNum = Number(disclosureKey);
      setOpenDisclosures(cur => (cur.has(keyNum) ? cur : new Set([...cur, keyNum])));
    }
    const roundFirstSeq = row?.closest<HTMLElement>("[data-first-seq]")?.dataset.firstSeq;
    if (roundFirstSeq != null) {
      handleToggleRound(Number(roundFirstSeq), true);
    }
    return row;
  }, [listRef, handleToggleRound]);

  const [toolTarget, setToolTarget] = useState<{ seq: number } | null>(null);
  const showContext = useCallback((seq: number): void => {
    pauseFollow();
    setContinueSearch(false);
    setSearchOpen(false);
    setLocated(seq);
    setFilter("all");
    setQuery("");
    setToolTarget({ seq });
  }, [pauseFollow]);

  // Only the errors view needs to capture the search state for Back. Other
  // matching rows can keep the same callback while typing or paging.
  const showErrorContext = useCallback((seq: number) => {
    const source = matches.errors.find(item => item.seq === seq) ?? matches.errors[0];
    if (source) setErrorOrigin({ seq: source.seq, query, searchOpen });
    showContext(seq);
  }, [query, searchOpen, showContext, matches.errors]);
  const revealContext = filter === "errors" ? showErrorContext : showContext;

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
    setExpanded((current) => (current.has(focusSeq) ? current : new Set([...current, focusSeq])));
    revealRow(focusSeq);
    // Wait for disclosures to open. A refresh may replace the row before paint;
    // only consume the request once its target has actually been revealed.
    const frame = window.requestAnimationFrame(() => {
      const row = revealRow(focusSeq);
      if (!row) return;
      appliedFocusRef.current = focusSeq;
      row.scrollIntoView({ block: "center", behavior: prefersReducedMotion() ? "auto" : "smooth" });
    });
    return () => window.cancelAnimationFrame(frame);
  }, [activity.items, focusSeq, revealRow]);

  const timelineEntries = useMemo(
    () => buildTimelineEntries({ shownItems, trimmedQuery, groupNative, focusSeq, filter }),
    [shownItems, trimmedQuery, groupNative, focusSeq, filter],
  );

  const expandable = useMemo(() => shownItems.filter(isExpandable), [shownItems]);
  const groupFirstSeqs = useMemo(
    () => timelineEntries.filter(entry => entry.kind !== "single").map(entry => entry.items[0].seq),
    [timelineEntries],
  );
  const hasGroups = groupFirstSeqs.length > 0;
  const anyGroupOpen = groupFirstSeqs.some(seq => openDisclosures.has(seq));
  const collapse = expandable.some(item => expanded.has(item.seq)) || (anyGroupOpen && hasGroups);
  const bulkLabel = collapse ? "Collapse all" : "Expand all";
  function toggleAll() {
    beforeBulkToggle();
    setOpenDisclosures(collapse ? new Set() : new Set(groupFirstSeqs));
    const roundFirstSeqs = new Set<number>();
    let prevRound: number | null | undefined = undefined;
    for (const entry of timelineEntries) {
      const first = entry.kind === "single" ? entry.item : entry.items[0];
      const r = first.roundNumber ?? null;
      if (r !== prevRound) {
        prevRound = r;
        if (r !== null) roundFirstSeqs.add(first.seq);
      }
    }
    if (roundFirstSeqs.size > 0) {
      setRoundOpenBySeq(current => {
        const next = new Map(current);
        for (const seq of roundFirstSeqs) next.set(seq, !collapse);
        return next;
      });
    }
    setExpanded(current => {
      const next = new Set(current);
      for (const { seq } of expandable) {
        if (collapse) next.delete(seq);
        else next.add(seq);
      }
      return next;
    });
  }
  const complete = !activity.hasMore && (roundScoped || activity.items.length === task.activityCount);
  const onlyPlaceholdersLoaded = items.length > 0 && visibleItems.length === 0;
  const contextAction = filter !== "all" || trimmedQuery !== "" ? revealContext : undefined;
  return (
    <section
      className="detail-section detail-section-inline log-stream"
      data-pinned={following || undefined}
      onKeyDown={(event) => {
        if (event.key !== "/" || event.metaKey || event.ctrlKey || event.altKey || event.defaultPrevented) return;
        const target = event.target as HTMLElement | null;
        if (target && (target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.tagName === "SELECT" || target.isContentEditable)) return;
        event.preventDefault();
        setErrorOrigin(null);
        focusSearch.current = true;
        setSearchOpen(true);
        searchField.current?.focus({ preventScroll: true });
      }}
    >
      <div ref={controlsRef} className="activity-controls activity-controls-unified"
        hidden={(!hasTimeline || onlyPlaceholdersLoaded) && !searchOpen && !activity.hasMore && !roundBar}>
        {roundBar && (
          <div className="flex flex-wrap items-center gap-2">
            {roundBar}
            {roundScoped && clientRef && (
              <button
                type="button"
                className="bench-copy"
                aria-label={`Plan and result for Round ${round}`}
                aria-expanded={summaryOpen}
                onClick={() => setSummaryOpen(open => !open)}
              >
                Plan &amp; result
              </button>
            )}
          </div>
        )}
        <div className="log-controls">
          <div className="log-controls-left">
            {matches.errors.length > 0 && (
              <button
                type="button"
                className="activity-error-pill tabular"
                aria-pressed={filter === "errors"}
                onClick={() => selectFilter(filter === "errors" ? "all" : "errors")}
              >
                {matches.errors.length} {matches.errors.length === 1 ? "error" : "errors"}
              </button>
            )}
            {!complete && <span className="activity-scope text-muted tabular">{visibleItems.length} loaded</span>}
            {errorOrigin && (
              <button type="button" className="bench-copy" onClick={returnToErrors}>
                <ArrowLeft size={14} aria-hidden />Back to errors
              </button>
            )}
          </div>
          <div className="activity-toolbar-utilities">
            <select
              className="activity-filter-select tabular"
              aria-label="Filter Activity"
              value={filter}
              onChange={(event) => selectFilter(event.target.value as ActivityFilter)}
            >
              {ACTIVITY_FILTERS.map((entry) => (
                <option key={entry.id} value={entry.id}>
                  {`${entry.label} (${matches[entry.id].length})`}
                </option>
              ))}
            </select>
            <ToolDurations items={matches.tools} onLocate={seq => {
              setViewMode("stream");
              setExpanded(current => current.has(seq) ? current : new Set([...current, seq]));
              revealContext(seq);
            }} />
            {shownItems.length > 1 && (
              <button
                type="button"
                className="bench-copy"
                aria-pressed={viewMode === "waterfall"}
                title={viewMode === "waterfall" ? "Switch to Stream view" : "Switch to Waterfall timeline view"}
                onClick={() => setViewMode((m) => (m === "waterfall" ? "stream" : "waterfall"))}
              >
                <BarChart2 size={13} aria-hidden />
                <span>{viewMode === "waterfall" ? "Stream" : "Waterfall"}</span>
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
            {viewMode === "stream" && shownItems.length > 0 && (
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
            {viewMode === "stream" && (expandable.length > 0 || hasGroups) && (
              <IconButton className="activity-expand-action"
                label={bulkLabel} title={bulkLabel} onClick={toggleAll}>
                {collapse ? <ChevronsDownUp size={15} aria-hidden /> : <ChevronsUpDown size={15} aria-hidden />}
              </IconButton>
            )}
          </div>
        </div>
        {searchOpen ? (
          <div
            className="activity-search activity-search-full"
            onKeyDown={(event) => {
              if (event.key !== "Escape" || event.nativeEvent.isComposing) return;
              event.preventDefault();
              event.stopPropagation();
              if (query !== "") {
                beforeFilter();
                setQuery("");
                setContinueSearch(false);
                searchField.current?.focus({ preventScroll: true });
              } else {
                closeSearch();
              }
            }}
          >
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
            />
            {trimmedQuery && filter !== "all" ? (
              <button
                type="button"
                className="bench-copy"
                aria-label="Reset Activity search and filter"
                onClick={() => {
                  selectFilter("all");
                  setQuery("");
                  setContinueSearch(false);
                  searchField.current?.focus();
                }}
              >
                Reset
              </button>
            ) : null}
            <button
              type="button"
              className="activity-search-close"
              aria-label="Close search"
              title="Close search"
              onClick={closeSearch}
            >
              <X size={12} strokeWidth={1.75} aria-hidden="true" />
            </button>
          </div>
        ) : null}
      </div>
      {summaryOpen && roundScoped && clientRef && (
        <RoundInlineSummary task={task} roundNumber={round} clientRef={clientRef} onCopyText={onCopyText} />
      )}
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
                      : `No ${filter === "errors" ? "reported errors" : filter === "tools" ? "tool calls" : filter === "edits" ? "edits" : "key milestones"}${complete ? "" : " in loaded events"}.`}
                  </p>
                )}
              </div>
            )
          ) : viewMode === "waterfall" ? (
            <ActivityWaterfall
              items={shownItems}
              onCopyText={onCopyText}
              onLocateInStream={(seq) => {
                setViewMode("stream");
                setExpanded((current) => (current.has(seq) ? current : new Set([...current, seq])));
                revealContext(seq);
              }}
            />
          ) : (
            <ul ref={listRef} className="activity-list" aria-label="Harness Activity timeline">
              <ActivityRounds entries={timelineEntries} rounds={rounds} task={task} clientRef={clientRef} onCopyText={onCopyText} latest={roundScoped ? null : task.rounds.observed}
                filtered={filter !== "all" || !!trimmedQuery} openBySeq={roundOpenBySeq} onToggleRound={handleToggleRound} toggleSection={toggleSection}>
                {entry => entry.kind === "single" ? (
                  <ActivityRow
                    key={entry.item.seq}
                    item={entry.item}
                    nativeChild={nativeChildren.has(entry.item.seq)}
                    expanded={expanded.has(entry.item.seq)}
                    located={located === entry.item.seq}
                    onToggle={toggle}
                    onCopyText={onCopyText}
                    onShowContext={contextAction}
                    onOpenWide={onOpenWide}
                    durationReferenceMs={durationReferences.get(entry.item.seq)}
                  />
                ) : (
                  <li
                    key={`${entry.kind}-${entry.items[0].seq}`}
                    className={`activity-row ${entry.kind === "turnBoundary" ? "activity-turn-group" : "activity-reasoning-group"}`}
                    data-kind={entry.items[0].kind}
                    data-source-round={entry.items[0].roundNumber}
                    data-disclosure-seq={entry.items[0].seq}
                  >
                    <details
                      className="activity-disclosure"
                      open={openDisclosures.has(entry.items[0].seq)}
                      onToggle={event => {
                        const seq = entry.items[0].seq;
                        const isOpen = event.currentTarget.open;
                        setOpenDisclosures(cur => {
                          if (cur.has(seq) === isOpen) return cur;
                          const next = new Set(cur);
                          if (isOpen) next.add(seq);
                          else next.delete(seq);
                          return next;
                        });
                      }}
                    >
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
                            onShowContext={filter === "errors" ? showErrorContext : undefined}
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
