/**
 * Activity: the read-only Harness timeline, ordered by `seq`, under the run
 * telemetry bar and behind a local filter + search row.
 *
 * A local filter (`All`, `Errors only`, `Tool calls`) and the search input
 * narrow what is rendered without changing what Activity means or how much was
 * captured: both are pure views over the already-read items.
 *
 * Activity is not a verdict and never changes Task status. A tool that the
 * Harness reported as an error is labelled as that report, a call still
 * awaiting its end is `running`, and an output the Harness never emitted is
 * stated as absent instead of being inferred from the Task outcome.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Download, Search } from "lucide-react";

import type { TaskRecord } from "../../api/types";
import type { ActivityFilter } from "../../model/activityFilters";
import { toggleIn } from "../../model/taskFilters";
import { useActivityUiCache } from "../../state/ActivityUiCacheContext";
import type { TaskActivityState } from "../../state/useTaskActivity";
import { ActivityRow } from "./ActivityRow";
import { ActivityToolGroup } from "./ActivityToolGroup";
import { groupActivityItems } from "./activityGrouping";
import { RunTelemetry } from "./RunTelemetry";
import { ACTIVITY_FILTERS, matchesFilter, matchesSearch, reportedError } from "./activityFacts";

export interface ActivityTabViewProps {
  readonly task: TaskRecord;
  readonly activity: TaskActivityState;
  /** Existing clipboard feedback: label and the complete text to copy. */
  readonly onCopyText: (label: string, text: string) => void;
  readonly onOpenWide?: (seq: number | null) => void;
  readonly onDownloadArchive?: () => void;
  readonly archiveDownloading?: boolean;
  readonly archiveNotice?: string | null;
  readonly initialErrors?: boolean;
  readonly focusSeq?: number | null;
  /** Hide RunTelemetry when Execution Summary is already rendered above in the Unified Task Panel. */
  readonly hideTelemetry?: boolean;
}

export function ActivityTabView({
  task,
  activity,
  onCopyText,
  onOpenWide,
  onDownloadArchive,
  archiveDownloading = false,
  archiveNotice = null,
  focusSeq = null,
  initialErrors = false,
  hideTelemetry = false,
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
  const [continueSearch, setContinueSearch] = useState(false);
  const listRef = useRef<HTMLUListElement | null>(null);
  /** The focus target already expanded and scrolled to, so a refresh is a no-op. */
  const appliedFocusRef = useRef<number | null>(null);

  // A new Task is a new timeline: drop expansion, the filter, and the search
  // from the previous selection.
  const [shownTaskId, setShownTaskId] = useState(task.id);
  if (shownTaskId !== task.id) {
    const nextCached = uiCache.read(task.id);
    setShownTaskId(task.id);
    setExpanded(nextCached?.expanded ?? new Set());
    setFilter(nextCached?.filter ?? "all");
    setQuery(nextCached?.query ?? "");
    setContinueSearch(false);
    appliedFocusRef.current = null;
  }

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
  const timelineEntries = useMemo(() => groupActivityItems(shownItems), [shownItems]);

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
        ?.scrollIntoView({ block: "center", behavior: "smooth" });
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
        return "全部";
      case "errors":
        return "错误";
      case "toolCalls":
        return "工具";
      case "messages":
        return "消息";
      case "notifications":
        return "通知";
      default:
        return fallback;
    }
  };

  return (
    <>
      {hideTelemetry ? null : <RunTelemetry key={`telemetry:${task.id}`} task={task} />}

      <section className={hideTelemetry ? "detail-section detail-section-inline" : "detail-section"}>
        {hideTelemetry ? (
          <div className="inline-activity-meta">
            <span
              className="activity-count tabular"
              title="已加载事件数 / Hub 采集总数"
            >
              已加载 {activity.items.length} / {task.activityCount}
              {activity.items.length === 0 ? "" : ` · ${reportedErrorCount} 条含错误`}
            </span>
            <span className="inline-activity-actions">
              {onDownloadArchive === undefined ? null : (
                <button
                  type="button"
                  className="task-section-link activity-archive-btn"
                  disabled={archiveDownloading}
                  onClick={onDownloadArchive}
                  title="下载完整未压缩的 Harness 原始 stdout 日志（events.jsonl）"
                >
                  <Download size={12} strokeWidth={1.75} aria-hidden="true" />
                  <span>{archiveDownloading ? "下载中…" : "原始日志"}</span>
                </button>
              )}
              {shownItems.length === 0 ? null : (
                <button
                  type="button"
                  className="task-section-link"
                  onClick={() => {
                    const last = listRef.current?.lastElementChild;
                    last?.scrollIntoView({ block: "nearest", behavior: "smooth" });
                  }}
                >
                  跳到最近
                </button>
              )}
            </span>
          </div>
        ) : (
          <div className="prompt-box-head">
            <h3 className="detail-section-title">日志记录</h3>
            <span className="header-spacer" />
            <span
              className="activity-count tabular"
              title="Loaded Activity items out of the total captured by the Hub, with reported errors in the loaded range"
            >
              已加载 {activity.items.length} / {task.activityCount}
              {activity.items.length === 0 ? "" : `，其中 ${reportedErrorCount} 条含错误`}
            </span>
            {onDownloadArchive === undefined ? null : (
              <button
                type="button"
                className="button button-sm button-ghost activity-archive-btn"
                disabled={archiveDownloading}
                onClick={onDownloadArchive}
                title="下载完整未压缩的 Harness 原始 stdout 日志（events.jsonl）"
              >
                <Download size={12} strokeWidth={1.75} aria-hidden="true" />
                <span>{archiveDownloading ? "下载中…" : "原始日志"}</span>
              </button>
            )}
            {onOpenWide === undefined ? null : (
              <button
                type="button"
                className="button button-sm button-ghost"
                onClick={() => onOpenWide(null)}
              >
                宽栏阅读
              </button>
            )}
            {shownItems.length === 0 ? null : (
              <button
                type="button"
                className="button button-sm button-ghost"
                onClick={() => {
                  const last = listRef.current?.lastElementChild;
                  last?.scrollIntoView({ block: "nearest", behavior: "smooth" });
                }}
              >
                跳到最近已加载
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
            <div className="activity-controls">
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
                    {entry.id === "errors" ? (
                      <span
                        className="activity-filter-count tabular"
                        data-empty={reportedErrorCount === 0 ? "true" : undefined}
                      >
                        <span className="activity-filter-dot" aria-hidden="true" />
                        {reportedErrorCount}
                      </span>
                    ) : null}
                  </button>
                ))}
              </div>
              <label className="activity-search">
                <Search size={13} strokeWidth={1.75} aria-hidden="true" />
                <input
                  type="search"
                  className="activity-search-input"
                  placeholder="搜索活动…"
                  aria-label="搜索活动"
                  value={query}
                  onChange={(event) => {
                    setQuery(event.target.value);
                    setContinueSearch(false);
                  }}
                />
              </label>
            </div>
            {shownItems.length === 0 ? (
              <p className="detail-empty">
                {trimmedQuery !== ""
                  ? `已加载的 ${activity.items.length} 条中没有匹配，另有 ${Math.max(
                      0,
                      task.activityCount - activity.items.length,
                    )} 条尚未搜索。`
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
                {timelineEntries.map((entry, index) =>
                  entry.type === "group" ? (
                    <ActivityToolGroup
                      key={`group:${entry.items[0].seq}`}
                      items={entry.items}
                      label={entry.label}
                      target={entry.target}
                      kind={entry.kind}
                      onCopyText={onCopyText}
                      focusSeq={focusSeq}
                      onOpenWide={onOpenWide}
                    />
                  ) : (
                    <ActivityRow
                      key={`item:${entry.item.seq}:${index}`}
                      item={entry.item}
                      expanded={expanded.has(entry.item.seq)}
                      onToggle={toggle}
                      onCopyText={onCopyText}
                      onShowContext={filter === "errors" ? showContext : undefined}
                      onOpenWide={onOpenWide}
                    />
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
                  ? "正在继续搜索…"
                  : "继续搜索后续记录"}
              </button>
            ) : null}
          </>
        )}

        {activity.hasMore ? (
          <button
            type="button"
            className="button button-sm activity-more"
            aria-busy={activity.loadingMore ? "true" : undefined}
            disabled={activity.loadingMore}
            onClick={() => {
              void activity.loadMore();
            }}
          >
            {activity.loadingMore ? "加载中…" : "加载更多记录"}
          </button>
        ) : null}
      </section>
    </>
  );
}
