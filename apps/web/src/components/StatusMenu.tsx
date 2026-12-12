/**
 * Status multi-select menu, shared by the canvas center island and the List
 * toolbar. A status with no Task inside the current perspective is stated and
 * disabled rather than offering a filter that would show nothing.
 */

import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Check, ChevronDown, SlidersHorizontal } from "lucide-react";

import type { TaskStatus } from "../api/types";
import { useEscapeLayer } from "../state/useEscapeLayer";
import { TASK_STATUSES, TASK_STATUS_META, formatCount } from "../format";
import { TaskStatusIcon } from "./StatusBadge";

const MENU_GAP = 6;

export function StatusMenu({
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
  const [position, setPosition] = useState({ left: 0, top: 0, width: 0 });

  useEscapeLayer(open, () => {
    setOpen(false);
    triggerRef.current?.focus();
  });

  useEffect(() => {
    if (!open) {
      return;
    }
    const firstItem = menuRef.current?.querySelector<HTMLElement>(
      '[role^="menuitem"]:not([disabled])',
    );
    firstItem?.focus();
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
    document.addEventListener("mousedown", onPointerDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
    };
  }, [open]);

  const onMenuKeyDown = (event: React.KeyboardEvent<HTMLDivElement>): void => {
    if (
      event.key !== "ArrowDown" &&
      event.key !== "ArrowUp" &&
      event.key !== "Home" &&
      event.key !== "End"
    ) {
      return;
    }
    const items = Array.from(
      menuRef.current?.querySelectorAll<HTMLElement>('[role^="menuitem"]:not([disabled])') ?? [],
    );
    if (items.length === 0) return;
    event.preventDefault();
    const current = items.indexOf(document.activeElement as HTMLElement);
    const next =
      event.key === "Home"
        ? 0
        : event.key === "End"
          ? items.length - 1
          : event.key === "ArrowDown"
            ? (current + 1) % items.length
            : (current - 1 + items.length) % items.length;
    items[next]?.focus();
  };

  useLayoutEffect(() => {
    const trigger = triggerRef.current;
    if (!open || !trigger) return;
    const measure = () => {
      const { left, bottom, width } = trigger.getBoundingClientRect();
      setPosition({ left, top: bottom + MENU_GAP, width });
    };
    measure();
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(measure);
    observer?.observe(trigger);
    window.addEventListener("resize", measure);
    window.addEventListener("scroll", measure, true);
    // If the parent popover was still animating, use its settled position.
    const parent = trigger.closest(".workspace-filter-popover");
    parent?.addEventListener("animationend", measure);
    return () => {
      observer?.disconnect();
      window.removeEventListener("resize", measure);
      window.removeEventListener("scroll", measure, true);
      parent?.removeEventListener("animationend", measure);
    };
  }, [open]);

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
        onClick={() => (open ? setOpen(false) : setOpen(true))}
        onKeyDown={(event) => {
          if (!open && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
            event.preventDefault();
            setOpen(true);
          }
        }}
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
              style={position}
              onKeyDown={onMenuKeyDown}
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
                    <span className="filter-status-icon" data-tone={status} aria-hidden="true">
                      <TaskStatusIcon status={status} />
                    </span>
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
