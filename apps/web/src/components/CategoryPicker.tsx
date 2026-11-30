/**
 * Shared category scope control for Board and List.
 *
 * A custom menu, not a native select: the trigger keeps the current category
 * and task count visible, while the menu supports pointer, arrow, Home/End,
 * Enter/Space, Escape, outside-click dismissal, and focus return.
 */

import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import type { KeyboardEvent as ReactKeyboardEvent } from "react";
import { createPortal } from "react-dom";
import { Check, ChevronDown } from "lucide-react";

import { ALL_TASKS } from "../model/taskCategories";
import type { TaskCategorySummary } from "../model/taskCategories";

/** One row in the menu: the reserved "All Tasks" scope plus each category. */
interface CategoryOption {
  readonly value: string;
  readonly name: string;
  readonly taskCount: number;
}

export interface CategoryScopeSummary {
  /** Tasks in the current scope (all of them when `All Tasks` is chosen). */
  readonly taskCount: number;
  /** Every loaded Task, the denominator for the `All Tasks` row. */
  readonly totalTaskCount: number;
}

const MENU_GAP = 6;
const VIEWPORT_PAD = 8;
const OPTION_HEIGHT = 32;

interface MenuPosition {
  readonly left: number;
  readonly top: number;
  readonly width: number;
}

export interface CategoryPickerProps {
  readonly categories: readonly TaskCategorySummary[];
  readonly currentCategory: string | null;
  /** Every loaded Task, so `All Tasks` states its own honest count. */
  readonly totalTaskCount: number;
  readonly onSelectCategory: (category: string) => void;
}

function optionLabel(option: CategoryOption): string {
  return `${option.name}, ${option.taskCount} ${
    option.taskCount === 1 ? "task" : "tasks"
  }`;
}

export function CategoryPicker({
  categories,
  currentCategory,
  totalTaskCount,
  onSelectCategory,
}: CategoryPickerProps) {
  const [open, setOpen] = useState(false);
  const [activeIndex, setActiveIndex] = useState(0);
  const [position, setPosition] = useState<MenuPosition>({
    left: VIEWPORT_PAD,
    top: VIEWPORT_PAD,
    // Replaced with the trigger's measured width before the menu is painted.
    width: 0,
  });
  const rootRef = useRef<HTMLDivElement | null>(null);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const menuRef = useRef<HTMLDivElement | null>(null);
  const menuId = useId();

  /* Listed first, because it is both the reset and the widest scope. Memoized:
     the menu-position effect keys on this list, and a new array each render
     would re-run it forever. */
  const options = useMemo<readonly CategoryOption[]>(
    () => [
      { value: ALL_TASKS, name: "All Tasks", taskCount: totalTaskCount },
      ...categories.map((category) => ({
        value: category.name,
        name: category.name,
        taskCount: category.taskCount,
      })),
    ],
    [categories, totalTaskCount],
  );
  const current = options.find((option) => option.value === currentCategory) ?? null;

  const optionCount = options.length;

  const close = useCallback((returnFocus: boolean) => {
    setOpen(false);
    if (returnFocus) {
      triggerRef.current?.focus();
    }
  }, []);

  const openMenu = useCallback(() => {
    const selectedIndex = options.findIndex((option) => option.value === currentCategory);
    setActiveIndex(selectedIndex < 0 ? 0 : selectedIndex);
    setOpen(true);
  }, [currentCategory, options]);

  const focusOption = useCallback((index: number) => {
    const items = menuRef.current?.querySelectorAll<HTMLElement>('[role="menuitemradio"]');
    items?.[index]?.focus();
  }, []);

  const moveActive = useCallback(
    (direction: 1 | -1) => {
      if (optionCount === 0) {
        return;
      }
      const next = (activeIndex + direction + optionCount) % optionCount;
      setActiveIndex(next);
      focusOption(next);
    },
    [activeIndex, focusOption, optionCount],
  );

  const jumpActive = useCallback(
    (index: number) => {
      if (optionCount === 0) {
        return;
      }
      const next = Math.min(optionCount - 1, Math.max(0, index));
      setActiveIndex(next);
      focusOption(next);
    },
    [focusOption, optionCount],
  );

  const choose = useCallback(
    (option: CategoryOption) => {
      onSelectCategory(option.value);
      close(true);
    },
    [close, onSelectCategory],
  );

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
      close(false);
    };
    document.addEventListener("mousedown", onPointerDown);
    return () => document.removeEventListener("mousedown", onPointerDown);
  }, [close, open]);

  useLayoutEffect(() => {
    if (!open) {
      return;
    }
    const trigger = triggerRef.current;
    if (!trigger) {
      return;
    }
    const rect = trigger.getBoundingClientRect();
    // The menu takes the trigger's own width: no wider menu, so option names
    // line up with the trigger's content instead of running out to the left.
    const width = rect.width;
    const left = Math.min(
      Math.max(VIEWPORT_PAD, rect.left),
      Math.max(VIEWPORT_PAD, window.innerWidth - width - VIEWPORT_PAD),
    );
    const estimatedHeight = Math.max(OPTION_HEIGHT, optionCount * OPTION_HEIGHT + 10);
    const below = rect.bottom + MENU_GAP;
    const above = rect.top - MENU_GAP - estimatedHeight;
    const top =
      below + estimatedHeight <= window.innerHeight - VIEWPORT_PAD || above < VIEWPORT_PAD
        ? below
        : above;
    setPosition({ left, top, width });
    const selectedIndex = options.findIndex((option) => option.value === currentCategory);
    const targetIndex = selectedIndex < 0 ? 0 : selectedIndex;
    const items = menuRef.current?.querySelectorAll<HTMLElement>('[role="menuitemradio"]');
    items?.[targetIndex]?.focus();
  }, [currentCategory, open, optionCount, options]);

  const handleKeyDown = useCallback(
    (event: ReactKeyboardEvent<HTMLDivElement>) => {
      if (!open) {
        if (event.key === "ArrowDown" || event.key === "ArrowUp") {
          event.preventDefault();
          event.stopPropagation();
          openMenu();
        }
        return;
      }

      // An open menu owns its keyboard input, including workspace shortcuts.
      event.stopPropagation();

      switch (event.key) {
        case "Escape":
          event.preventDefault();
          close(true);
          break;
        case "ArrowDown":
          event.preventDefault();
          moveActive(1);
          break;
        case "ArrowUp":
          event.preventDefault();
          moveActive(-1);
          break;
        case "Home":
          event.preventDefault();
          jumpActive(0);
          break;
        case "End":
          event.preventDefault();
          jumpActive(optionCount - 1);
          break;
        case "Tab":
          close(false);
          break;
        default:
          break;
      }
    },
    [close, jumpActive, moveActive, open, openMenu, optionCount],
  );

  return (
    <div className="category-picker" ref={rootRef} onKeyDown={handleKeyDown}>
      <button
        ref={triggerRef}
        type="button"
        className="category-picker-trigger"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? menuId : undefined}
        aria-label={
          current === null
            ? "Category: none. Choose category"
            : `Category: ${current.name}, ${current.taskCount} ${
                current.taskCount === 1 ? "task" : "tasks"
              }. Choose category`
        }
        title={current === null ? "No categories" : `Category: ${current.name}`}
        disabled={options.length === 0}
        onClick={() => {
          if (open) {
            close(true);
          } else {
            openMenu();
          }
        }}
      >
        <span className="category-picker-kicker">CATEGORY</span>
        <span className="category-picker-value truncate">
          {current?.name ?? "None"}
        </span>
        {current === null ? null : (
          <span className="category-picker-count tabular">{current.taskCount}</span>
        )}
        <ChevronDown size={12} aria-hidden="true" className="category-picker-chevron" />
      </button>

      {open
        ? createPortal(
            <div
              ref={menuRef}
              id={menuId}
              className="category-picker-menu"
              role="menu"
              aria-label="Task category"
              style={{ left: position.left, top: position.top, width: position.width }}
            >
              {options.map((option, index) => {
                const selected = option.value === currentCategory;
                const allScope = option.value === ALL_TASKS;
                return (
                  <button
                    key={allScope ? "__all__" : option.value}
                    type="button"
                    className="category-picker-option"
                    data-all={allScope ? "true" : undefined}
                    role="menuitemradio"
                    aria-checked={selected}
                    aria-label={optionLabel(option)}
                    data-active={selected}
                    tabIndex={index === activeIndex ? 0 : -1}
                    onMouseEnter={() => setActiveIndex(index)}
                    onClick={() => choose(option)}
                  >
                    <span className="category-picker-option-name truncate">
                      {option.name}
                    </span>
                    <span className="category-picker-option-count tabular">
                      {option.taskCount}
                    </span>
                    {/* Reserved in both states, so selecting never shifts text. */}
                    <span className="category-picker-check" aria-hidden="true">
                      {selected ? <Check size={12} /> : null}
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
