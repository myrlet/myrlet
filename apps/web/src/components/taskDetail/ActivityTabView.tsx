import { MenuItem } from "../../shared/ui/DropdownMenu";
import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { ArrowDownToLine, ArrowUpToLine, Activity, Search, X } from "lucide-react";

import type { ActivityItem, TaskRecord } from "../../api/types";
import type { ActivityFilter } from "../../model/activityFilters";
import { toggleIn } from "../../shared/toggleIn";
import { useActivityUiCache } from "../../state/ActivityUiCacheContext";
import { DetailActionMenu } from "../../shared/ui/DetailActionMenu";
import type { TaskActivityState } from "../../state/useTaskActivity";
import { useActivityScroll } from "./useActivityScroll";
import { ActivityTime } from "./activity/rowParts";
import { ActivityRow, isExpandable } from "./ActivityRow";
import { ActivitySpark } from "./ActivitySpark";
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
    reasoningSummary(item.data) === null &&
    reasoningText(item.data) === null
  );
}

export interface ActivityTabViewProps {
  readonly task: TaskRecord;
  readonly activity: TaskActivityState;
  /** Existing clipboard feedback: label and the complete text to copy. */
  readonly onCopyText: (label: string, text: string) => void;
  readonly onOpenWide?: (seq: number | null) => void;
  readonly initialErrors?: boolean;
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
  return <ActivityTimeline key={props.task.id} {...props} />;
}

function ActivityTimeline({
  task,
  activity,
  onCopyText,
  onOpenWide,
  focusSeq = null,
  initialErrors = false,
  round = null,
  groupNative = false,
}: ActivityTabViewProps) {
  const hasTimeline = task.activityCount > 0 || activity.items.length > 0;
  const roundScoped = round !== null;
  /*
   * A captured timeline that is not read yet is pending on the first paint too:
   * `activityCount` already proves items exist, so an opened tab states that it
   * is loading instead of claiming it has nothing.
   */
  const pending = activity.loading || (activity.items.length === 0 && activity.awaitingFirstPage);
  const uiCache = useActivityUiCache();
  const cachedUi = uiCache.read(task.id);
  const [expanded, setExpanded] = useState<ReadonlySet<number>>(() => cachedUi?.expanded ?? new Set());
  const [filter, setFilter] = useState<ActivityFilter>(initialErrors ? "errors" : (cachedUi?.filter ?? "all"));
  const [query, setQuery] = useState(initialErrors ? "" : (cachedUi?.query ?? ""));
  // The compact toolbar shows a search icon; the full-width field opens on demand.
  const [searchOpen, setSearchOpen] = useState(() => (initialErrors ? "" : (cachedUi?.query ?? "")).trim() !== "");
  const searchFieldId = useId();
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const searchTriggerRef = useRef<HTMLButtonElement | null>(null);
  const [continueSearch, setContinueSearch] = useState(false);
  const {
    listRef,
    sentinelRef,
    controlsRef,
    jumpToLatest,
    away,
    jumpToLive,
    pauseFollow,
    offscreenNewCount,
    goToBottom,
    goToTop,
  } = useActivityScroll(task.id, activity, focusSeq, uiCache);
  const appliedFocusRef = useRef<number | null>(null);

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

  const prefersReducedMotion = (): boolean =>
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches;

  useEffect(() => {
    uiCache.write(task.id, { ...uiCache.read(task.id), filter, query, expanded });
  }, [expanded, filter, query, task.id, uiCache]);

  const toggle = useCallback(
    (seq: number) => {
      pauseFollow();
      setExpanded((current) => toggleIn(current, seq));
    },
    [pauseFollow],
  );

  const reportedErrorCount = activity.items.filter(reportedError).length;
  const trimmedQuery = query.trim();
  const shownItems = useMemo(
    () => activity.items.filter((item) => matchesFilter(item, filter) && matchesSearch(item, trimmedQuery)),
    [activity.items, filter, trimmedQuery],
  );
  // Group only complete, observed native turn spans. A missing boundary, a second
  // start, or conflicting native IDs leaves those rows directly under the Round.
  const nativeChildren = useMemo(() => {
    const children = new Set<number>();
    if (!groupNative) return children;
    const visible = new Set(shownItems.map((item) => item.seq));
    let start: ActivityItem | null = null;
    let entries: number[] = [];
    for (const item of activity.items) {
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
  }, [activity.items, groupNative, shownItems]);

  const showContext = (seq: number): void => {
    setFilter("all");
    setQuery("");
    window.requestAnimationFrame(() => {
      window.requestAnimationFrame(() => {
        listRef.current?.querySelector<HTMLElement>(`[data-seq="${seq}"]`)?.scrollIntoView({ block: "center" });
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

  function expandAll(open: boolean) {
    pauseFollow();
    setExpanded(open ? new Set(shownItems.filter(isExpandable).map((item) => item.seq)) : new Set());
    listRef.current?.querySelectorAll<HTMLDetailsElement>(".activity-reasoning-disclosure").forEach((group) => {
      group.open = open;
    });
  }
  function jump(seq: number, dragging = false) {
    pauseFollow();
    const row = listRef.current?.querySelector<HTMLElement>(`[data-seq="${seq}"]`);
    const group = row?.closest<HTMLDetailsElement>("details.activity-reasoning-disclosure");
    if (group) group.open = true;
    row?.scrollIntoView({ block: "center", behavior: dragging || prefersReducedMotion() ? "auto" : "smooth" });
  }
  return (
    <section className="detail-section detail-section-inline log-stream">
      <div ref={controlsRef} className="activity-controls activity-controls-unified">        <div className="log-controls">
          <div className="log-filters" role="group" aria-label="Filter Activity">
            {ACTIVITY_FILTERS.map((entry) => (
              <button
                key={entry.id}
                type="button"
                aria-pressed={filter === entry.id}
                onClick={() => {
                  pauseFollow();
                  setFilter(entry.id);
                }}
              >
                {entry.label}
                {entry.id === "errors" && <span className="tabular"> {reportedErrorCount}</span>}
              </button>
            ))}
          </div>
          <span
            className="activity-count tabular"
            title={
              roundScoped
                ? `Loaded ${activity.items.length} entries from Round ${round}`
                : `Loaded ${activity.items.length} of ${task.activityCount}`
            }
          >
            {roundScoped
              ? `${shownItems.length} in Round ${round}`
              : jumpToLatest && activity.hasMore
                ? `Loading ${activity.items.length}/${task.activityCount}`
                : `${shownItems.length}/${task.activityCount}`}
          </span>
          <div className="activity-toolbar-utilities">
            <button
              ref={searchTriggerRef}
              className="bench-copy"
              aria-label="Search Activity"
              title="Search Activity"
              aria-expanded={searchOpen}
              onClick={() => (searchOpen ? closeSearch() : setSearchOpen(true))}
            >
              <Search size={13} />
              <span>Search</span>
            </button>
            <button className="icon-button" title="Top" aria-label="Top" onClick={goToTop}>
              <ArrowUpToLine size={14} />
            </button>
            <button className="icon-button" title="Bottom" aria-label="Bottom" onClick={goToBottom}>
              <ArrowDownToLine size={14} />
            </button>
            <RunTelemetry task={task} />
            {!!shownItems.length && (
              <DetailActionMenu label="More Activity actions">
                <MenuItem className="activity-overflow-item" onClick={() => expandAll(true)}>
                  Expand all
                </MenuItem>
                <MenuItem className="activity-overflow-item" onClick={() => expandAll(false)}>
                  Collapse all
                </MenuItem>
              </DetailActionMenu>
            )}
          </div>
        </div>
        {searchOpen ? (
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
                pauseFollow();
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
        <ActivitySpark items={shownItems} onJump={jump} />
      </div>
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

      {activity.items.length === 0 ? (
        activity.error ? null : (
          <div className="activity-empty" role="status">
            <Activity size={20} aria-hidden="true" />
            <p>
              {pending
                ? "Loading Activity…"
                : hasTimeline
                  ? "Activity is not loaded yet."
                  : roundScoped
                    ? `No Activity was captured for Round ${round}.`
                    : "No Activity captured yet."}
            </p>
          </div>
        )
      ) : (
        <>
          {shownItems.length === 0 ? (
            <div className="activity-empty" role="status">
              <Search size={20} aria-hidden="true" />
              <p>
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
                      : "No reported errors."
                    : activity.items.length < task.activityCount
                      ? `No Activity of this kind in the loaded ${activity.items.length} of ${task.activityCount} entries.`
                      : "No Activity of this kind was captured."}
              </p>
            </div>
          ) : (
            <ul ref={listRef} className="activity-list" aria-label="Harness Activity timeline">
              {timelineEntries.map((entry) =>
                entry.kind === "single" ? (
                  <ActivityRow
                    key={entry.item.seq}
                    item={entry.item}
                    nativeChild={nativeChildren.has(entry.item.seq)}
                    expanded={expanded.has(entry.item.seq)}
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
                      <summary className="log-line">
                        <span className="log-time">
                          {entry.items[0].timestampMs != null ? (
                            <ActivityTime ms={entry.items[0].timestampMs} />
                          ) : (
                            formatSeq(entry.items[0].seq)
                          )}
                        </span>
                        <span className="log-kind">think</span>
                        <span className="log-summary">{entry.items.length} empty reasoning steps</span>
                      </summary>
                      <ul className="activity-reasoning-children">
                        {entry.items.map((item) => (
                          <ActivityRow
                            key={item.seq}
                            item={item}
                            nativeChild={nativeChildren.has(item.seq)}
                            expanded={expanded.has(item.seq)}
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
              {activity.loadingMore || continueSearch ? "Continuing search…" : "Search more records"}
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
      {task.status === "running" && task.run?.endedAtMs == null && away && (
        <button className="jump-live" onClick={jumpToLive}>
          ↓ Jump to live{offscreenNewCount ? ` · ${offscreenNewCount}` : ""}
        </button>
      )}
    </section>
  );
}
