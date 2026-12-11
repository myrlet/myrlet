/**
 * Activity: the read-only Harness timeline, ordered by `seq`, under the run
 * telemetry bar and behind a local filter + search row.
 *
 * A local filter (`All`, `Errors`, `Tools`, `Msgs`) and the search input
 * narrow what is rendered without changing what Activity means or how much was
 * captured: both are pure views over the already-read items. The compact
 * toolbar keeps the filter tabs and icon actions on one or two rows, and opens
 * the search field full width from its icon.
 *
 * Activity is not a verdict and never changes Task status. A tool that the
 * Harness reported as an error is labelled as that report, a call still
 * awaiting its end is `running`, and an output the Harness never emitted is
 * stated as absent instead of being inferred from the Task outcome.
 */

import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import {
  ArrowDownToLine,
  ArrowUpToLine,
  Brain,
  ChevronRight,
  Download,
  FileText,
  Search,
  X,
} from "lucide-react";

import type { ActivityItem, TaskRecord } from "../../api/types";
import { isOmitted } from "../../api/types";
import type { ActivityFilter } from "../../model/activityFilters";
import { toggleIn } from "../../model/taskFilters";
import { useActivityUiCache } from "../../state/ActivityUiCacheContext";
import { DetailActionMenu } from "./DetailActionMenu";
import type { TaskActivityState } from "../../state/useTaskActivity";
import { ActivityRow } from "./ActivityRow";
import { RunTelemetry } from "./RunTelemetry";
import {
  ACTIVITY_FILTERS,
  matchesFilter,
  matchesSearch,
  reasoningSummary,
  reasoningText,
  reportedError,
} from "./activityFacts";

const formatSeq = (seq: number): string => `#${String(seq).padStart(3, "0")}`;

/** A reasoning block with neither provider summary nor emitted text. */
function isEmptyReasoning(item: ActivityItem): boolean {
  return (
    item.kind === "reasoning" &&
    !isOmitted(item.data) &&
    reasoningSummary(item.data) === null &&
    reasoningText(item.data) === null
  );
}

/**
 * Less-frequent Activity actions in one quiet menu: the raw archive download,
 * the last message, and the Top/Latest jumps. The trigger stays a real button
 * so keyboard and touch reach the same actions that the old icon row exposed.
 */
function ActivityOverflowMenu({
  hasRows,
  archiveDownloading,
  onDownloadArchive,
  onTop,
  onLatest,
  onOpenLastMessage,
}: {
  readonly hasRows: boolean;
  readonly archiveDownloading: boolean;
  readonly onDownloadArchive?: () => void;
  readonly onTop: () => void;
  readonly onLatest: () => void;
  readonly onOpenLastMessage?: () => void;
}) {
  return (
    <DetailActionMenu label="More Activity actions" variant="activity">
      {onOpenLastMessage === undefined ? null : (
        <button
          type="button"
          role="menuitem"
          className="activity-overflow-item"
          onClick={onOpenLastMessage}
        >
          <FileText size={12} strokeWidth={1.75} aria-hidden="true" />
          <span>Last message</span>
        </button>
      )}
      {onDownloadArchive === undefined ? null : (
        <button
          type="button"
          role="menuitem"
          className="activity-overflow-item"
          disabled={archiveDownloading}
          onClick={onDownloadArchive}
        >
          <Download size={12} strokeWidth={1.75} aria-hidden="true" />
          <span>{archiveDownloading ? "Downloading raw logs…" : "Download raw logs"}</span>
        </button>
      )}
      {hasRows ? (
        <>
          <button
            type="button"
            role="menuitem"
            className="activity-overflow-item"
            onClick={onTop}
          >
            <ArrowUpToLine size={12} strokeWidth={1.75} aria-hidden="true" />
            <span>Jump to first event</span>
          </button>
          <button
            type="button"
            role="menuitem"
            className="activity-overflow-item"
            onClick={onLatest}
          >
            <ArrowDownToLine size={12} strokeWidth={1.75} aria-hidden="true" />
            <span>Jump to latest event</span>
          </button>
        </>
      ) : null}
    </DetailActionMenu>
  );
}

export interface ActivityTabViewProps {
  readonly task: TaskRecord;
  readonly activity: TaskActivityState;
  /** Existing clipboard feedback: label and the complete text to copy. */
  readonly onCopyText: (label: string, text: string) => void;
  readonly onOpenWide?: (seq: number | null) => void;
  readonly onDownloadArchive?: () => void;
  readonly onOpenLastMessage?: () => void;
  readonly archiveDownloading?: boolean;
  readonly archiveNotice?: string | null;
  readonly initialErrors?: boolean;
  readonly focusSeq?: number | null;
  /** Hide RunTelemetry when Execution Summary is already rendered above in the Unified Task Panel. */
  readonly hideTelemetry?: boolean;
  /** Expanded workbench width: the compact toolbar shows every action inline. */
  readonly wide?: boolean;
}

/** Per-Task Activity scroll position preserved across Overview ↔ Activity tab switches. */
const activityScrollTopByTask = new Map<string, number>();

export function ActivityTabView({
  task,
  activity,
  onCopyText,
  onOpenWide,
  onDownloadArchive,
  onOpenLastMessage,
  archiveDownloading = false,
  archiveNotice = null,
  focusSeq = null,
  initialErrors = false,
  hideTelemetry = false,
  wide = false,
}: ActivityTabViewProps) {
  const hasTimeline = task.activityCount > 0 || activity.items.length > 0;
  /*
   * A captured timeline that is not read yet is pending on the first paint too:
   * `activityCount` already proves items exist, so an opened tab states that it
   * is loading instead of claiming it has nothing.
   */
  const pending =
    activity.loading || (activity.items.length === 0 && activity.awaitingFirstPage);
  const uiCache = useActivityUiCache();
  const cachedUi = uiCache.read(task.id);
  const [expanded, setExpanded] = useState<ReadonlySet<number>>(
    () => cachedUi?.expanded ?? new Set(),
  );
  const [filter, setFilter] = useState<ActivityFilter>(initialErrors ? "errors" : cachedUi?.filter ?? "all");
  const [query, setQuery] = useState(initialErrors ? "" : cachedUi?.query ?? "");
  // The compact toolbar shows a search icon; the full-width field opens on demand.
  const [searchOpen, setSearchOpen] = useState(
    () => (initialErrors ? "" : cachedUi?.query ?? "").trim() !== "",
  );
  const searchFieldId = useId();
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const searchTriggerRef = useRef<HTMLButtonElement | null>(null);
  const [continueSearch, setContinueSearch] = useState(false);
  const [followLive, setFollowLive] = useState(false);
  const hasSavedScroll = activityScrollTopByTask.has(task.id);
  const [jumpToLatest, setJumpToLatest] = useState(focusSeq === null && !hasSavedScroll);
  const [freshSeqs, setFreshSeqs] = useState<ReadonlySet<number>>(() => new Set());
  const [offscreenNewCount, setOffscreenNewCount] = useState(0);
  const seenMaxSeqRef = useRef<number | null>(null);
  const restoredScrollRef = useRef(false);
  const listRef = useRef<HTMLUListElement | null>(null);
  const sentinelRef = useRef<HTMLDivElement | null>(null);
  /** The focus target already expanded and scrolled to, so a refresh is a no-op. */
  const appliedFocusRef = useRef<number | null>(null);

  // A new Task is a new timeline: drop expansion, the filter, and the search
  // from the previous selection.
  const [shownTaskId, setShownTaskId] = useState(task.id);
  if (shownTaskId !== task.id) {
    const nextCached = uiCache.read(task.id);
    const nextHasSavedScroll = activityScrollTopByTask.has(task.id);
    setShownTaskId(task.id);
    setExpanded(nextCached?.expanded ?? new Set());
    setFilter(nextCached?.filter ?? "all");
    setQuery(nextCached?.query ?? "");
    setSearchOpen((nextCached?.query ?? "").trim() !== "");
    setContinueSearch(false);
    setFollowLive(false);
    setJumpToLatest(focusSeq === null && !nextHasSavedScroll);
    setFreshSeqs(new Set());
    setOffscreenNewCount(0);
    seenMaxSeqRef.current = null;
    restoredScrollRef.current = false;
    appliedFocusRef.current = null;
  }

  // Opening the search field moves focus into it without stealing focus on mount.
  useEffect(() => {
    if (searchOpen) {
      searchInputRef.current?.focus();
    }
  }, [searchOpen]);

  const closeSearch = useCallback(() => {
    setQuery("");
    setContinueSearch(false);
    setSearchOpen(false);
    window.requestAnimationFrame(() => searchTriggerRef.current?.focus());
  }, []);

  // Persist and restore per-Task scroll position across Overview ↔ Activity tab switches (O3).
  useEffect(() => {
    const container = listRef.current?.closest<HTMLElement>(".detail-body") ?? null;
    if (!container) return;
    if (!restoredScrollRef.current && focusSeq === null) {
      const saved = activityScrollTopByTask.get(task.id);
      if (saved !== undefined && activity.items.length > 0) {
        restoredScrollRef.current = true;
        window.requestAnimationFrame(() => {
          container.scrollTop = saved;
        });
      }
    }
    const onScroll = (): void => {
      activityScrollTopByTask.set(task.id, container.scrollTop);
      const distanceFromBottom =
        container.scrollHeight - container.scrollTop - container.clientHeight;
      if (distanceFromBottom <= 80) {
        setOffscreenNewCount(0);
      }
    };
    container.addEventListener("scroll", onScroll, { passive: true });
    return () => container.removeEventListener("scroll", onScroll);
  }, [activity.items.length, focusSeq, task.id]);

  // Highlight newly arrived live items without flashing the initial page load.
  const lastSeq = activity.items.length > 0 ? activity.items[activity.items.length - 1].seq : null;
  useEffect(() => {
    if (lastSeq === null) return;
    const prevMax = seenMaxSeqRef.current;
    if (prevMax === null) {
      seenMaxSeqRef.current = lastSeq;
      return;
    }
    if (lastSeq > prevMax) {
      const incoming = activity.items
        .filter((item) => item.seq > prevMax)
        .map((item) => item.seq);
      seenMaxSeqRef.current = lastSeq;
      if (incoming.length > 0) {
        setFreshSeqs(new Set(incoming));
        const container = listRef.current?.closest<HTMLElement>(".detail-body") ?? null;
        if (!followLive && container) {
          const distanceFromBottom =
            container.scrollHeight - container.scrollTop - container.clientHeight;
          if (distanceFromBottom > 80) {
            setOffscreenNewCount((count) => count + incoming.length);
          }
        }
        const timer = window.setTimeout(() => setFreshSeqs(new Set()), 1400);
        return () => window.clearTimeout(timer);
      }
    }
    return undefined;
  }, [activity.items, followLive, lastSeq]);

  const prefersReducedMotion = (): boolean =>
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches;

  const resolveScrollBehavior = (
    requested: ScrollBehavior,
    container: HTMLElement | null,
    targetTop?: number,
  ): ScrollBehavior => {
    if (requested !== "smooth" || prefersReducedMotion()) {
      return "auto";
    }
    if (
      container !== null &&
      targetTop !== undefined &&
      container.clientHeight > 0 &&
      Math.abs(targetTop - container.scrollTop) > container.clientHeight
    ) {
      return "auto";
    }
    return "smooth";
  };

  const scrollToBottom = useCallback((requested: ScrollBehavior = "auto") => {
    const container = listRef.current?.closest<HTMLElement>(".detail-body") ?? null;
    if (container) {
      const behavior = resolveScrollBehavior(requested, container, container.scrollHeight);
      container.scrollTo({ top: container.scrollHeight, behavior });
    } else {
      const behavior = prefersReducedMotion() ? "auto" : requested;
      listRef.current?.lastElementChild?.scrollIntoView({ block: "end", behavior });
    }
  }, []);

  const scrollToTop = useCallback((requested: ScrollBehavior = "auto") => {
    const container = listRef.current?.closest<HTMLElement>(".detail-body") ?? null;
    if (container) {
      const behavior = resolveScrollBehavior(requested, container, 0);
      container.scrollTo({ top: 0, behavior });
    } else {
      const behavior = prefersReducedMotion() ? "auto" : requested;
      listRef.current?.firstElementChild?.scrollIntoView({ block: "start", behavior });
    }
  }, []);

  // Follow live: page forward to the tail and keep the newest row in view.
  useEffect(() => {
    if (!followLive) return;
    if (activity.error !== null || activity.loading || activity.loadingMore) return;
    if (activity.hasMore) {
      void activity.loadMore();
      return;
    }
    scrollToBottom("smooth");
  }, [activity, followLive, lastSeq, scrollToBottom]);

  // Entering Activity (or clicking Latest): page to the tail and jump to the bottom.
  useEffect(() => {
    if (!jumpToLatest || focusSeq !== null) return;
    if (activity.error !== null) {
      setJumpToLatest(false);
      return;
    }
    if (activity.loading || activity.loadingMore || activity.awaitingFirstPage) return;
    if (activity.hasMore) {
      void activity.loadMore();
      return;
    }
    if (activity.items.length === 0) {
      setJumpToLatest(false);
      return;
    }
    let frame2 = 0;
    const frame1 = window.requestAnimationFrame(() => {
      frame2 = window.requestAnimationFrame(() => {
        scrollToBottom("auto");
        setJumpToLatest(false);
      });
    });
    return () => {
      window.cancelAnimationFrame(frame1);
      window.cancelAnimationFrame(frame2);
    };
  }, [activity, focusSeq, jumpToLatest, scrollToBottom]);

  // Infinite scroll: automatically load the next page when approaching the bottom.
  useEffect(() => {
    if (
      jumpToLatest ||
      followLive ||
      !activity.hasMore ||
      activity.loading ||
      activity.loadingMore ||
      activity.error !== null
    ) {
      return;
    }
    const sentinel = sentinelRef.current;
    if (sentinel === null || typeof IntersectionObserver === "undefined") {
      return;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          void activity.loadMore();
        }
      },
      { rootMargin: "240px 0px" },
    );
    observer.observe(sentinel);
    return () => observer.disconnect();
  }, [activity, followLive, jumpToLatest]);

  useEffect(() => {
    uiCache.write(task.id, { filter, query, expanded });
  }, [expanded, filter, query, task.id, uiCache]);

  const toggle = useCallback((seq: number) => {
    setExpanded((current) => toggleIn(current, seq));
  }, []);

  const reportedErrorCount = activity.items.filter(reportedError).length;
  const trimmedQuery = query.trim();
  const shownItems = useMemo(
    () =>
      activity.items.filter(
        (item) => matchesFilter(item, filter) && matchesSearch(item, trimmedQuery),
      ),
    [activity.items, filter, trimmedQuery],
  );

  const showContext = (seq: number): void => {
    setFilter("all");
    setQuery("");
    window.requestAnimationFrame(() => {
      window.requestAnimationFrame(() => {
        listRef.current
          ?.querySelector<HTMLElement>(`[data-seq="${seq}"]`)
          ?.scrollIntoView({ block: "center" });
      });
    });
  };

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
    if (
      continueSearch &&
      (trimmedQuery === "" || shownItems.length > 0 || !activity.hasMore)
    ) {
      setContinueSearch(false);
    }
  }, [activity.hasMore, continueSearch, shownItems.length, trimmedQuery]);

  // Auto-page forward when a caller focuses a tail seq (e.g. from Recent Activity)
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
    setExpanded((current) =>
      current.has(focusSeq) ? current : new Set([...current, focusSeq]),
    );
    const scrollToTarget = (): void => {
      listRef.current
        ?.querySelector<HTMLElement>(`[data-seq="${focusSeq}"]`)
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
  }, [activity.items, focusSeq]);

  const filterLabel = (id: ActivityFilter, fallback: string): string => {
    switch (id) {
      case "all":
        return "All";
      case "errors":
        return "Errors";
      case "toolCalls":
        return "Tools";
      case "messages":
        return "Msgs";
      default:
        return fallback;
    }
  };

  /* Collapse only consecutive Reasoning rows that have neither a provider
     summary nor emitted text. Nonempty reasoning keeps its own row, and an
     intervening action, message, or nonempty block ends the group. */
  const timelineEntries = useMemo(() => {
    const out: Array<
      | { readonly kind: "single"; readonly item: ActivityItem }
      | { readonly kind: "reasoningGroup"; readonly items: ActivityItem[] }
    > = [];
    for (const item of shownItems) {
      if (isEmptyReasoning(item)) {
        const last = out[out.length - 1];
        if (last?.kind === "reasoningGroup") {
          last.items.push(item);
          continue;
        }
        if (last?.kind === "single" && isEmptyReasoning(last.item)) {
          out[out.length - 1] = { kind: "reasoningGroup", items: [last.item, item] };
          continue;
        }
      }
      out.push({ kind: "single", item });
    }
    return out;
  }, [shownItems]);

  return (
    <>
      <RunTelemetry key={`telemetry:${task.id}`} task={task} />

      <section className={hideTelemetry ? "detail-section detail-section-inline" : "detail-section"}>
        {hideTelemetry ? null : (
          <div className="prompt-box-head">
            <h3 className="detail-section-title">Event log</h3>
            <span className="header-spacer" />
            <span
              className="activity-count tabular"
              title="Loaded Activity items out of the total captured by the Hub, with reported errors in the loaded range"
            >
              Loaded {activity.items.length} / {task.activityCount}
              {activity.items.length === 0 ? "" : `, ${reportedErrorCount} with errors`}
            </span>
            {onDownloadArchive === undefined ? null : (
              <button
                type="button"
                className="button button-sm button-ghost activity-archive-btn"
                disabled={archiveDownloading}
                onClick={onDownloadArchive}
                title="Download the complete, uncompressed Harness raw stdout log (events.jsonl)"
              >
                <Download size={12} strokeWidth={1.75} aria-hidden="true" />
                <span>{archiveDownloading ? "Downloading…" : "Raw logs"}</span>
              </button>
            )}
            {onOpenWide === undefined ? null : (
              <button
                type="button"
                className="button button-sm button-ghost"
                onClick={() => onOpenWide(null)}
              >
                Wide view
              </button>
            )}
            {shownItems.length === 0 ? null : (
              <button
                type="button"
                className="button button-sm button-ghost"
                onClick={() => {
                  const last = listRef.current?.lastElementChild;
                  last?.scrollIntoView({ block: "nearest", behavior: prefersReducedMotion() ? "auto" : "smooth" });
                }}
              >
                Jump to latest loaded
              </button>
            )}
          </div>
        )}

        {archiveNotice ? (
          <p className="activity-archive-notice" role="status">
            {archiveNotice}
          </p>
        ) : null}

        {activity.error ? (
          <div className="alert alert-error" role="alert">
            <span>{activity.error}</span>
            <button
              type="button"
              className="button button-sm"
              onClick={() => {
                void activity.retry();
              }}
            >
              Retry
            </button>
          </div>
        ) : null}

        {!hasTimeline ? (
          <p className="detail-empty">
            {pending
              ? "Loading Activity…"
              : "No Activity captured. The Process executor captures none, and a Harness that emits no structured output leaves this empty."}
          </p>
        ) : activity.items.length === 0 ? (
          <p className="detail-empty">
            {pending ? "Loading Activity…" : "Activity is not loaded yet."}
          </p>
        ) : (
          <>
            <div className={hideTelemetry ? "activity-controls activity-controls-unified" : "activity-controls"}>
              <div className="activity-filter" role="group" aria-label="Filter Activity">
                {ACTIVITY_FILTERS.map((entry) => (
                  <button
                    key={entry.id}
                    type="button"
                    className="activity-filter-btn"
                    data-active={filter === entry.id}
                    aria-pressed={filter === entry.id}
                    onClick={() => setFilter(entry.id)}
                  >
                    {filterLabel(entry.id, entry.label)}
                    {entry.id === "errors" && reportedErrorCount > 0 ? (
                      <span
                        className="activity-filter-count tabular"
                        title={`${reportedErrorCount} reported errors in the loaded ${activity.items.length} of ${task.activityCount} entries`}
                      >
                        {reportedErrorCount}
                      </span>
                    ) : null}
                  </button>
                ))}
              </div>
              {hideTelemetry && !searchOpen ? (
                <button
                  ref={searchTriggerRef}
                  type="button"
                  className="activity-util-btn activity-util-icon activity-search-trigger"
                  aria-label="Search Activity"
                  aria-expanded="false"
                  title="Search Activity"
                  onClick={() => setSearchOpen(true)}
                >
                  <Search size={13} strokeWidth={1.75} aria-hidden="true" />
                </button>
              ) : null}
              {hideTelemetry ? null : (
                <label className="activity-search">
                  <Search size={13} strokeWidth={1.75} aria-hidden="true" />
                  <input
                    type="search"
                    className="activity-search-input"
                    placeholder="Search…"
                    aria-label="Search Activity"
                    value={query}
                    onChange={(event) => {
                      setQuery(event.target.value);
                      setContinueSearch(false);
                    }}
                  />
                </label>
              )}
              {hideTelemetry ? (
                <div className="activity-toolbar-utilities">
                  <span
                    className="activity-count tabular"
                    title={
                      filter !== "all" || query.trim() !== ""
                        ? `${shownItems.length} matching in ${activity.items.length} loaded of ${task.activityCount} total events`
                        : `Loaded ${activity.items.length} of ${task.activityCount} events`
                    }
                  >
                    {jumpToLatest && activity.hasMore
                      ? `Loading latest (${activity.items.length}/${task.activityCount})…`
                      : `${shownItems.length}/${task.activityCount}`}
                  </span>
                  {offscreenNewCount > 0 ? (
                    <button
                      type="button"
                      className="activity-util-btn activity-new-events-chip"
                      onClick={() => {
                        setOffscreenNewCount(0);
                        scrollToBottom("auto");
                      }}
                    >
                      {offscreenNewCount} new {offscreenNewCount === 1 ? "event" : "events"} ↓
                    </button>
                  ) : null}
                  {onOpenLastMessage !== undefined ? (
                    <button
                      type="button"
                      className="activity-util-btn activity-util-icon"
                      onClick={onOpenLastMessage}
                      aria-label="Last message"
                      title="View last assistant message as Markdown"
                    >
                      <FileText size={12} strokeWidth={1.75} aria-hidden="true" />
                    </button>
                  ) : null}
                  {task.status === "dispatched" ? (
                    <button
                      type="button"
                      className="activity-util-btn activity-follow-btn"
                      data-active={followLive ? "true" : undefined}
                      aria-pressed={followLive}
                      onClick={() => setFollowLive((current) => !current)}
                      title="Automatically follow new Activity events as they arrive"
                    >
                      <span className="activity-follow-dot" aria-hidden="true" />
                      <span>{followLive ? "Following" : "Follow"}</span>
                    </button>
                  ) : null}
                  {shownItems.length === 0 && onDownloadArchive === undefined ? null : (
                    <ActivityOverflowMenu
                      hasRows={shownItems.length > 0}
                      archiveDownloading={archiveDownloading}
                      onDownloadArchive={onDownloadArchive}
                      onTop={() => {
                        setJumpToLatest(false);
                        scrollToTop();
                      }}
                      onLatest={() => {
                        if (activity.hasMore) {
                          setJumpToLatest(true);
                        } else {
                          scrollToBottom("auto");
                        }
                      }}
                    />
                  )}
                </div>
              ) : null}
              {hideTelemetry && searchOpen ? (
                <label className="activity-search activity-search-full">
                  <Search size={13} strokeWidth={1.75} aria-hidden="true" />
                  <input
                    id={searchFieldId}
                    ref={searchInputRef}
                    type="search"
                    className="activity-search-input"
                    placeholder="Search Activity…"
                    aria-label="Search Activity"
                    value={query}
                    onChange={(event) => {
                      setQuery(event.target.value);
                      setContinueSearch(false);
                    }}
                    onKeyDown={(event) => {
                      if (event.key !== "Escape") return;
                      event.stopPropagation();
                      if (query !== "") {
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
            </div>
            {shownItems.length === 0 ? (
              <p className="detail-empty">
                {trimmedQuery !== ""
                  ? (() => {
                      const loaded = activity.items.length;
                      const unloaded = Math.max(0, task.activityCount - loaded);
                      const unit = loaded === 1 ? "entry" : "entries";
                      return unloaded > 0
                        ? `No match in the loaded ${loaded} ${unit}; ${unloaded} more not yet loaded.`
                        : `No match in ${loaded} ${unit}.`;
                    })()
                  : filter === "errors"
                    ? activity.items.length < task.activityCount
                      ? `No reported errors in the loaded ${activity.items.length} of ${task.activityCount} entries.`
                      : "No tool call was reported as an error."
                    : activity.items.length < task.activityCount
                      ? `No Activity of this kind in the loaded ${activity.items.length} of ${task.activityCount} entries.`
                      : "No Activity of this kind was captured."}
              </p>
            ) : (
              <ul ref={listRef} className="activity-list" aria-label="Harness Activity timeline">
                {timelineEntries.map((entry) =>
                  entry.kind === "single" ? (
                    <ActivityRow
                      key={entry.item.seq}
                      item={entry.item}
                      expanded={expanded.has(entry.item.seq)}
                      fresh={freshSeqs.has(entry.item.seq)}
                      onToggle={toggle}
                      onCopyText={onCopyText}
                      onShowContext={filter === "errors" ? showContext : undefined}
                      onOpenWide={onOpenWide}
                    />
                  ) : (
                    <li
                      key={`reasoning-${entry.items[0].seq}`}
                      className="activity-row activity-reasoning-group"
                      data-kind="reasoning"
                      data-empty-reasoning="true"
                    >
                      <details className="activity-reasoning-disclosure">
                        <summary className="activity-toggle">
                          <span className="activity-icon" aria-hidden="true">
                            <Brain size={14} strokeWidth={1.75} />
                          </span>
                          <span className="activity-seq mono tabular">
                            {formatSeq(entry.items[0].seq)}–{formatSeq(entry.items[entry.items.length - 1].seq)}
                          </span>
                          <ChevronRight size={12} strokeWidth={1.75} className="activity-chevron" aria-hidden="true" />
                          <span className="activity-row-head">
                            <span className="activity-kind">Reasoning</span>
                            <span className="activity-summary-line tabular">
                              {entry.items.length} empty reasoning steps
                            </span>
                          </span>
                        </summary>
                        <ul className="activity-reasoning-children">
                          {entry.items.map((item) => (
                            <ActivityRow
                              key={item.seq}
                              item={item}
                              expanded={expanded.has(item.seq)}
                              fresh={freshSeqs.has(item.seq)}
                              onToggle={toggle}
                              onCopyText={onCopyText}
                              onShowContext={filter === "errors" ? showContext : undefined}
                              onOpenWide={onOpenWide}
                            />
                          ))}
                        </ul>
                      </details>
                    </li>
                  ),
                )}
              </ul>
            )}
            {trimmedQuery !== "" && shownItems.length === 0 && activity.hasMore ? (
              <button
                type="button"
                className="button button-sm"
                aria-busy={activity.loadingMore || continueSearch ? "true" : undefined}
                disabled={activity.loadingMore || continueSearch}
                onClick={() => setContinueSearch(true)}
              >
                {activity.loadingMore || continueSearch
                  ? "Continuing search…"
                  : "Search more records"}
              </button>
            ) : null}
          </>
        )}

        {activity.hasMore ? (
          <div ref={sentinelRef} className="activity-load-sentinel">
            <button
              type="button"
              className="button button-sm activity-more"
              aria-busy={activity.loadingMore ? "true" : undefined}
              disabled={activity.loadingMore}
              onClick={() => {
                void activity.loadMore();
              }}
            >
              {activity.loadingMore ? "Loading…" : "Load more records"}
            </button>
          </div>
        ) : null}
      </section>
    </>
  );
}
