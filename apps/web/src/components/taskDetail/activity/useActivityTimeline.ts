import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { ActivityFilter } from "../../../model/activityFilters";
import { activityDurationReferences } from "../../../model/activityTiming";
import { toggleIn } from "../../../shared/toggleIn";
import { useActivityUiCache } from "../../../state/ActivityUiCacheContext";
import { isExpandable } from "../ActivityRow";
import type { ActivityTabViewProps } from "../ActivityTabView";
import { isMessagePlaceholder, matchesFilter, matchesSearch, reportedError } from "../activityFacts";
import { useActivityScroll } from "../useActivityScroll";
import { buildTimelineEntries, computeNativeChildren } from "./activityTimelineModel";

const prefersReducedMotion = (): boolean =>
  typeof window !== "undefined" &&
  typeof window.matchMedia === "function" &&
  window.matchMedia("(prefers-reduced-motion: reduce)").matches;

/** Keep search, expansion and focus anchored to the same scoped and filtered events. */
export function useActivityTimeline({
  task, activity, rounds = [], initialFilter, focusSeq = null, round = null, groupNative = false,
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

  function openSearch() {
    setErrorOrigin(null);
    focusSearch.current = true;
    setSearchOpen(true);
  }

  const closeSearch = useCallback(() => {
    if (query) beforeFilter();
    setQuery("");
    setContinueSearch(false);
    focusSearch.current = true;
    setSearchOpen(false);
  }, [query, beforeFilter]);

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

  function locateInStream(seq: number) {
    setViewMode("stream");
    setExpanded(current => current.has(seq) ? current : new Set([...current, seq]));
    revealContext(seq);
  }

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
  const collapse = expandable.some(item => expanded.has(item.seq)) || anyGroupOpen;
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

  return {
    hasTimeline, pending, complete, onlyPlaceholdersLoaded, items, visibleItems, shownItems,
    filter, selectFilter, trimmedQuery, matchCount: matches.all.length, viewMode, locateInStream,
    controlsRef, sentinelRef, following, jumpToLatest, offscreenNewCount,
    openSearch, searchOpen, searchField, continueSearch, setContinueSearch,
    toolbar: {
      matches, filter, selectFilter, loaded: complete ? null : visibleItems.length,
      returnToErrors: errorOrigin ? returnToErrors : null, locateInStream,
      viewMode, setViewMode, followingLatest: following && task.status === "running",
      jumpToLatest, jumpToTop: () => { setLocated(null); goToTop(); },
      canExpand: expandable.length > 0 || hasGroups, collapse, toggleAll,
      searchOpen, openSearch, closeSearch, searchTriggerRef, searchField,
      query, trimmedQuery, beforeFilter, setQuery, setLocated, setContinueSearch,
    },
    stream: {
      listRef, timelineEntries, rounds, task, roundScoped, filtered: filter !== "all" || !!trimmedQuery,
      roundOpenBySeq, handleToggleRound, toggleSection, nativeChildren, expanded, located, toggle,
      contextAction, groupContextAction: filter === "errors" ? showErrorContext : undefined,
      durationReferences, openDisclosures, setOpenDisclosures,
    },
  };
}
