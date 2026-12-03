/**
 * Status multi-select menu, shared by the canvas center island and the List
 * toolbar. A status with no Task inside the current perspective is stated and
 * disabled rather than offering a filter that would show nothing.
 */

import { useEffect, useId, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Check, ChevronDown, SlidersHorizontal } from "lucide-react";

import type { TaskStatus } from "../api/types";
import { TASK_STATUSES, TASK_STATUS_META, formatCount } from "../format";
import { TaskStatusIcon } from "./StatusBadge";

const MENU_GAP = 6;
const VIEWPORT_PAD = 8;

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
        // The open menu owns Escape: close only it, before the workspace
        // shortcut handler can treat the same key as "clear the filter".
        event.preventDefault();
        event.stopPropagation();
        setOpen(false);
        triggerRef.current?.focus();
      }
    };
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown, true);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown, true);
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
