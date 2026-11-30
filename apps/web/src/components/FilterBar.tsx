/**
 * Unified filter and view bar: the one place every narrowing action lives.
 *
 * Left side is the filter set — perspective (`Active` / `All`), category scope,
 * a multi-select status menu, and the inline query. Right side is whatever the
 * current view owns (Board: legend, Fit/Arrange/Restore/Inspector; List: sort,
 * expand-all, Inspector). The bar never mutates a Task; it only decides which
 * loaded Tasks a view shows.
 *
 * All menus are custom (no native `<select>`), close on outside press and on
 * Escape, and return focus to their trigger so keyboard flow survives.
 */

import { useEffect, useId, useMemo, useRef, useState } from "react";
import type { KeyboardEvent as ReactKeyboardEvent } from "react";
import { createPortal } from "react-dom";
import {
  Check,
  ChevronDown,
  Search,
  SlidersHorizontal,
  X,
} from "lucide-react";

import type { TaskStatus } from "../api/types";
import { TASK_STATUS_META, TASK_STATUSES, formatCount } from "../format";
import type { TaskCategorySummary } from "../model/taskCategories";
import {
  ACTIVE_STATUSES,
  type TaskPerspective,
  type TaskSort,
  type TaskSortKey,
} from "../model/taskFilters";
import { CategoryPicker } from "./CategoryPicker";

const MENU_GAP = 6;
const VIEWPORT_PAD = 8;

export interface FilterBarProps {
  readonly perspective: TaskPerspective;
  readonly activeCount: number;
  /** Tasks in the current category scope. */
  readonly totalCount: number;
  /** Every loaded Task, the honest count for the `All Tasks` scope. */
  readonly allTasksCount: number;
  readonly onSelectPerspective: (perspective: TaskPerspective) => void;

  readonly statuses: ReadonlySet<TaskStatus>;
  /** Counts inside the perspective, before the status narrowing. */
  readonly statusCounts: Readonly<Record<TaskStatus, number>>;
  readonly onToggleStatus: (status: TaskStatus) => void;
  readonly onClearStatuses: () => void;

  readonly query: string;
  readonly onChangeQuery: (query: string) => void;

  readonly categories: readonly TaskCategorySummary[];
  readonly currentCategory: string | null;
  readonly onSelectCategory: (category: string) => void;

  /** List-only sort control; omit for Board. */
  readonly sort?: TaskSort | null;
  readonly onSort?: (key: TaskSortKey) => void;

  readonly children?: React.ReactNode;
}

function StatusMenu({
  statuses,
  counts,
  onToggle,
  onClear,
}: {
  readonly statuses: ReadonlySet<TaskStatus>;
  readonly counts: Readonly<Record<TaskStatus, number>>;
  readonly onToggle: (status: TaskStatus) => void;
  readonly onClear: () => void;
}) {
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const menuRef = useRef<HTMLDivElement | null>(null);
  const menuId = useId();
  const [position, setPosition] = useState({ left: VIEWPORT_PAD, top: VIEWPORT_PAD });

  useEffect(() => {
    if (!open) {
      return;
    }
    const onPointerDown = (event: MouseEvent): void => {
      const target = event.target;
      if (
        target instanceof Node &&
        (rootRef.current?.contains(target) || menuRef.current?.contains(target))
      ) {
        return;
      }
      setOpen(false);
    };
    const onKeyDown = (event: KeyboardEvent): void => {
      if (event.key === "Escape") {
        event.preventDefault();
        setOpen(false);
        triggerRef.current?.focus();
      }
    };
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [open]);

  const openMenu = (): void => {
    const rect = triggerRef.current?.getBoundingClientRect();
    if (rect) {
      setPosition({ left: rect.left, top: rect.bottom + MENU_GAP });
    }
    setOpen(true);
  };

  const label =
    statuses.size === 0
      ? "Status"
      : statuses.size === 1
        ? TASK_STATUS_META[[...statuses][0]].label
        : `${statuses.size} statuses`;

  return (
    <div className="filter-status" ref={rootRef}>
      <button
        ref={triggerRef}
        type="button"
        className="filter-chip"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? menuId : undefined}
        data-active={statuses.size > 0}
        onClick={() => (open ? setOpen(false) : openMenu())}
      >
        <SlidersHorizontal size={12} aria-hidden="true" />
        <span>{label}</span>
        <ChevronDown size={11} aria-hidden="true" />
      </button>
      {open
        ? createPortal(
            <div
              ref={menuRef}
              id={menuId}
              className="filter-status-menu"
              role="menu"
              aria-label="Filter by status"
              style={{ left: position.left, top: position.top }}
            >
              {TASK_STATUSES.map((status) => {
                const checked = statuses.has(status);
                const inPerspective = counts[status] > 0;
                return (
                  <button
                    key={status}
                    type="button"
                    className="filter-status-option"
                    role="menuitemcheckbox"
                    aria-checked={checked}
                    data-disabled={!inPerspective ? "true" : undefined}
                    disabled={!inPerspective}
                    onClick={() => onToggle(status)}
                  >
                    <span className="filter-status-check" aria-hidden="true">
                      {checked ? <Check size={12} /> : null}
                    </span>
                    <span className="state-dot" data-state={status} aria-hidden="true" />
                    <span className="filter-status-label">{TASK_STATUS_META[status].label}</span>
                    <span className="tabular muted">{formatCount(counts[status])}</span>
                  </button>
                );
              })}
              {statuses.size > 0 ? (
                <button
                  type="button"
                  className="filter-status-clear"
                  role="menuitem"
                  onClick={onClear}
                >
                  Clear status filter
                </button>
              ) : null}
            </div>,
            document.body,
          )
        : null}
    </div>
  );
}

function SortMenu({
  sort,
  onSort,
}: {
  readonly sort: TaskSort | null;
  readonly onSort: (key: TaskSortKey) => void;
}) {
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const menuRef = useRef<HTMLDivElement | null>(null);
  const menuId = useId();
  const [position, setPosition] = useState({ left: VIEWPORT_PAD, top: VIEWPORT_PAD });

  useEffect(() => {
    if (!open) {
      return;
    }
    const onPointerDown = (event: MouseEvent): void => {
      const target = event.target;
      if (
        target instanceof Node &&
        (rootRef.current?.contains(target) || menuRef.current?.contains(target))
      ) {
        return;
      }
      setOpen(false);
    };
    const onKeyDown = (event: KeyboardEvent): void => {
      if (event.key === "Escape") {
        event.preventDefault();
        setOpen(false);
        triggerRef.current?.focus();
      }
    };
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [open]);

  const options: readonly { key: TaskSortKey; label: string }[] = [
    { key: "status", label: "Attention" },
    { key: "progress", label: "Progress" },
    { key: "updated", label: "Updated" },
  ];
  const activeLabel =
    sort === null ? "Sort" : options.find((option) => option.key === sort.key)?.label ?? "Sort";

  const openMenu = (): void => {
    const rect = triggerRef.current?.getBoundingClientRect();
    if (rect) {
      setPosition({ left: rect.left - 80, top: rect.bottom + MENU_GAP });
    }
    setOpen(true);
  };

  return (
    <div className="filter-sort" ref={rootRef}>
      <button
        ref={triggerRef}
        type="button"
        className="filter-chip"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? menuId : undefined}
        data-active={sort !== null}
        onClick={() => (open ? setOpen(false) : openMenu())}
      >
        <span>{activeLabel}</span>
        <ChevronDown size={11} aria-hidden="true" />
      </button>
      {open
        ? createPortal(
            <div
              ref={menuRef}
              id={menuId}
              className="filter-status-menu"
              role="menu"
              aria-label="Sort tasks"
              style={{ left: Math.max(VIEWPORT_PAD, position.left), top: position.top }}
            >
              {options.map((option) => {
                const active = sort?.key === option.key;
                return (
                  <button
                    key={option.key}
                    type="button"
                    className="filter-status-option"
                    role="menuitemradio"
                    aria-checked={active}
                    onClick={() => {
                      onSort(option.key);
                      setOpen(false);
                      triggerRef.current?.focus();
                    }}
                  >
                    <span className="filter-status-check" aria-hidden="true">
                      {active ? <Check size={12} /> : null}
                    </span>
                    <span className="filter-status-label">{option.label}</span>
                    <span className="tabular muted">
                      {active ? (sort.direction === "asc" ? "↑" : "↓") : ""}
                    </span>
                  </button>
                );
              })}
            </div>,
            document.body,
          )
        : null}
    </div>
  );
}

export function FilterBar(props: FilterBarProps) {
  const {
    perspective,
    activeCount,
    totalCount,
    allTasksCount,
    onSelectPerspective,
    statuses,
    statusCounts,
    onToggleStatus,
    onClearStatuses,
    query,
    onChangeQuery,
    categories,
    currentCategory,
    onSelectCategory,
    sort = null,
    onSort,
    children,
  } = props;

  const searchRef = useRef<HTMLInputElement | null>(null);
  const statusPills = useMemo(
    () => [...statuses].map((status) => ({ status, label: TASK_STATUS_META[status].label })),
    [statuses],
  );

  const onSearchKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>): void => {
    if (event.key === "Escape" && query !== "") {
      event.preventDefault();
      event.stopPropagation();
      onChangeQuery("");
    }
  };

  return (
    <div className="filter-bar" role="toolbar" aria-label="Filters and view controls">
      <div className="filter-bar-left">
        <div className="perspective-switch" role="group" aria-label="Task perspective">
          <button
            type="button"
            className="perspective-btn"
            data-active={perspective === "active"}
            aria-pressed={perspective === "active"}
            onClick={() => onSelectPerspective("active")}
            title="Held, Queued, and Dispatched Tasks"
          >
            <span>Active</span>
            <span className="tabular">{formatCount(activeCount)}</span>
          </button>
          <button
            type="button"
            className="perspective-btn"
            data-active={perspective === "all"}
            aria-pressed={perspective === "all"}
            onClick={() => onSelectPerspective("all")}
            title="Every loaded Task"
          >
            <span>All</span>
            <span className="tabular">{formatCount(totalCount)}</span>
          </button>
        </div>

        <CategoryPicker
          categories={categories}
          currentCategory={currentCategory}
          totalTaskCount={allTasksCount}
          onSelectCategory={onSelectCategory}
        />

        <StatusMenu
          statuses={statuses}
          counts={statusCounts}
          onToggle={onToggleStatus}
          onClear={onClearStatuses}
        />

        <label className="filter-search">
          <Search size={12} aria-hidden="true" />
          <input
            ref={searchRef}
            type="search"
            className="filter-search-input"
            placeholder="Search tasks…"
            aria-label="Search tasks"
            value={query}
            onChange={(event) => onChangeQuery(event.target.value)}
            onKeyDown={onSearchKeyDown}
          />
          {query === "" ? null : (
            <button
              type="button"
              className="filter-search-clear"
              aria-label="Clear search"
              onClick={() => onChangeQuery("")}
            >
              <X size={11} aria-hidden="true" />
            </button>
          )}
        </label>

        {statusPills.length === 0 ? null : (
          <div className="filter-pills" aria-label="Active status filters">
            {statusPills.map((pill) => (
              <span className="filter-pill-token" key={pill.status}>
                <span className="state-dot" data-state={pill.status} aria-hidden="true" />
                <span>{pill.label}</span>
                <button
                  type="button"
                  className="filter-pill-clear"
                  aria-label={`Remove ${pill.label} filter`}
                  onClick={() => onToggleStatus(pill.status)}
                >
                  <X size={10} aria-hidden="true" />
                </button>
              </span>
            ))}
          </div>
        )}
      </div>

      <div className="filter-bar-right">
        {onSort === undefined ? null : <SortMenu sort={sort} onSort={onSort} />}
        {children}
      </div>
    </div>
  );
}

/** Shared with the tests: the states the Active perspective contains. */
export const ACTIVE_PERSPECTIVE_STATUSES = ACTIVE_STATUSES;

/** Board-only switch: keep non-matching cards (dim) or hide them. */
export function BoardFilterMode({
  mode,
  onChange,
  disabled,
}: {
  readonly mode: "dim" | "hide";
  readonly onChange: (mode: "dim" | "hide") => void;
  readonly disabled: boolean;
}) {
  return (
    <div
      className="filter-mode-switch"
      role="group"
      aria-label="Filtered cards"
      title="When a status filter is active: keep cards in place or hide them"
      aria-disabled={disabled}
    >
      <button
        type="button"
        className="filter-mode-btn"
        data-active={mode === "dim"}
        aria-pressed={mode === "dim"}
        onClick={() => onChange("dim")}
      >
        Dim
      </button>
      <button
        type="button"
        className="filter-mode-btn"
        data-active={mode === "hide"}
        aria-pressed={mode === "hide"}
        onClick={() => onChange("hide")}
      >
        Hide
      </button>
    </div>
  );
}

/** A removable pill for a filter applied outside the control bar's own menus. */
export function FilterToken({
  label,
  onClear,
}: {
  readonly label: string;
  readonly onClear: () => void;
}) {
  return (
    <span className="filter-pill-token" data-external="true">
      <span>{label}</span>
      <button
        type="button"
        className="filter-pill-clear"
        aria-label={`Clear ${label}`}
        onClick={onClear}
      >
        <X size={10} aria-hidden="true" />
      </button>
    </span>
  );
}
