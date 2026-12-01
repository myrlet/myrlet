/**
 * Bottom status bar: pure state and canvas control.
 *
 * Left: the five honest status counters that double as quick filters (they stay
 * in sync with the control bar's status menu). Right: the honest `visible /
 * total` hit count, relations, Board zoom, and the shortcut entry points.
 *
 * The counters never claim a verdict: `Handling ended` is a Worker observation,
 * not success, and a count is always a plain Hub fact.
 */

import { useEffect, useRef, useState } from "react";

import type { TaskStatus } from "../api/types";
import { TASK_STATUSES, TASK_STATUS_META, formatCount } from "../format";

export interface StatusBarProps {
  /** Counts inside the current perspective, before the status narrowing. */
  readonly perspectiveCounts: Readonly<Record<TaskStatus, number>>;
  readonly statuses: ReadonlySet<TaskStatus>;
  readonly onToggleStatus: (status: TaskStatus) => void;
  readonly totalTasks: number;
  /** Tasks left after the narrowing; equals `totalTasks` when none is set. */
  readonly visibleTasks: number;
  /** A Worker focus narrows both views; it is not a status narrowing. */
  readonly focusLabel?: string | null;
  /** The inline query narrows without touching the status set. */
  readonly queryActive?: boolean;
  readonly relationCount: number;
  readonly zoomPercent: number | null;
  readonly onZoomIn: () => void;
  readonly onZoomOut: () => void;
  readonly onZoomReset: () => void;
  readonly onOpenPalette: () => void;
  readonly onOpenShortcuts: () => void;
  readonly onToggleInspector: () => void;
}

export function StatusBar(props: StatusBarProps) {
  const {
    perspectiveCounts,
    statuses,
    onToggleStatus,
    totalTasks,
    visibleTasks,
    focusLabel = null,
    queryActive = false,
    relationCount,
    zoomPercent,
    onZoomIn,
    onZoomOut,
    onZoomReset,
    onOpenPalette,
    onOpenShortcuts,
    onToggleInspector,
  } = props;

  const filtering = statuses.size > 0 || focusLabel !== null || queryActive;

  /* Phones cannot hold five counters beside the totals: they collapse into one
     menu that names the current narrowing. Escape closes it first. */
  const [compact, setCompact] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const menuRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (typeof window.matchMedia !== "function") {
      return;
    }
    const media = window.matchMedia("(max-width: 820px)");
    const sync = (): void => {
      setCompact(media.matches);
      if (!media.matches) {
        setMenuOpen(false);
      }
    };
    sync();
    media.addEventListener("change", sync);
    return () => media.removeEventListener("change", sync);
  }, []);

  useEffect(() => {
    if (!menuOpen) {
      return;
    }
    const onPointerDown = (event: MouseEvent): void => {
      const target = event.target;
      if (target instanceof Node && menuRef.current?.contains(target)) {
        return;
      }
      setMenuOpen(false);
    };
    document.addEventListener("mousedown", onPointerDown);
    return () => document.removeEventListener("mousedown", onPointerDown);
  }, [menuOpen]);

  const activeLabel =
    statuses.size === 0
      ? "All statuses"
      : statuses.size === 1
        ? TASK_STATUS_META[[...statuses][0]].label
        : `${statuses.size} statuses`;

  const counter = (status: TaskStatus) => (
    <button
      key={status}
      type="button"
      className="status-counter"
      data-tone={status}
      data-active={statuses.has(status)}
      aria-pressed={statuses.has(status)}
      disabled={perspectiveCounts[status] === 0 && !statuses.has(status)}
      onClick={() => onToggleStatus(status)}
    >
      <span className="state-dot" data-state={status} aria-hidden="true" />
      <span>{TASK_STATUS_META[status].label}</span>
      <span className="tabular">{formatCount(perspectiveCounts[status])}</span>
    </button>
  );

  return (
    <footer className="status-bar">
      <div className="status-bar-left">
        {compact ? (
          <div className="status-filter" ref={menuRef}>
            <button
              type="button"
              className="status-filter-trigger"
              data-active={statuses.size > 0}
              aria-haspopup="menu"
              aria-expanded={menuOpen}
              aria-label={`Filter by status — ${activeLabel}`}
              onClick={() => setMenuOpen((current) => !current)}
            >
              <span className="status-filter-label">{activeLabel}</span>
              <span className="tabular muted">{visibleTasks}</span>
            </button>
            {menuOpen ? (
              <div className="status-filter-menu" role="menu" aria-label="Filter by status">
                {TASK_STATUSES.map((status) => (
                  <button
                    key={status}
                    type="button"
                    className="status-filter-option"
                    role="menuitemcheckbox"
                    aria-checked={statuses.has(status)}
                    data-active={statuses.has(status)}
                    disabled={perspectiveCounts[status] === 0 && !statuses.has(status)}
                    onClick={() => onToggleStatus(status)}
                  >
                    <span className="state-dot" data-state={status} aria-hidden="true" />
                    <span className="status-filter-option-label">
                      {TASK_STATUS_META[status].label}
                    </span>
                    <span className="tabular muted">{formatCount(perspectiveCounts[status])}</span>
                  </button>
                ))}
              </div>
            ) : null}
          </div>
        ) : (
          TASK_STATUSES.map(counter)
        )}
      </div>

      <div className="status-bar-right">
        <span className="mono" title="Tasks and relationships in the current scope and filter">
          {filtering ? `${visibleTasks} / ${totalTasks} tasks` : `${totalTasks} tasks`}
          {" · "}
          {relationCount} relations
        </span>
        {focusLabel === null ? null : (
          <span className="status-focus mono" title="Worker focus narrows both views">
            {focusLabel}
          </span>
        )}
        {zoomPercent === null ? null : (
          <span className="status-zoom" aria-label="Board zoom">
            <button
              type="button"
              className="status-zoom-btn"
              aria-label="Zoom out"
              title="Zoom out"
              onClick={onZoomOut}
            >
              −
            </button>
            <button
              type="button"
              className="status-zoom-value mono tabular"
              aria-label="Reset zoom to 100%"
              title="Reset zoom to 100%"
              onClick={onZoomReset}
            >
              {zoomPercent}%
            </button>
            <button
              type="button"
              className="status-zoom-btn"
              aria-label="Zoom in"
              title="Zoom in"
              onClick={onZoomIn}
            >
              +
            </button>
          </span>
        )}
        <span className="status-hints">
          <button
            type="button"
            className="status-hint"
            title="Open the Command Palette (⌘K)"
            aria-label="Open the Command Palette"
            onClick={onOpenPalette}
          >
            ⌘K
          </button>
          <span aria-hidden="true"> · </span>
          <button
            type="button"
            className="status-hint"
            title="Toggle the Inspector (I)"
            aria-label="Toggle the Inspector"
            onClick={onToggleInspector}
          >
            I
          </button>
          <span aria-hidden="true"> · </span>
          <button
            type="button"
            className="status-hint"
            title="Show keyboard shortcuts (?)"
            aria-label="Show keyboard shortcuts"
            onClick={onOpenShortcuts}
          >
            ?
          </button>
        </span>
      </div>
    </footer>
  );
}
