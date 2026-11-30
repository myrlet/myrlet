/**
 * Shared category scope control for Board and List.
 *
 * A custom menu, not a native select: the trigger keeps the current category
 * and task count visible, while the menu supports pointer, arrow, Home/End,
 * Enter/Space, Escape, outside-click dismissal, and focus return.
 */

import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import type { KeyboardEvent as ReactKeyboardEvent } from "react";
import { createPortal } from "react-dom";
import { Check, ChevronDown } from "lucide-react";

import type { TaskCategorySummary } from "../model/taskCategories";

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
  readonly onSelectCategory: (category: string) => void;
}

function optionLabel(category: TaskCategorySummary): string {
  return `${category.name}, ${category.taskCount} ${
    category.taskCount === 1 ? "task" : "tasks"
  }`;
}

export function CategoryPicker({
  categories,
  currentCategory,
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

  const current = categories.find((category) => category.name === currentCategory) ?? null;

  const close = useCallback((returnFocus: boolean) => {
    setOpen(false);
    if (returnFocus) {
      triggerRef.current?.focus();
    }
  }, []);

  const openMenu = useCallback(() => {
    const selectedIndex = categories.findIndex(
      (category) => category.name === currentCategory,
    );
    setActiveIndex(selectedIndex < 0 ? 0 : selectedIndex);
    setOpen(true);
  }, [categories, currentCategory]);

  const focusOption = useCallback((index: number) => {
    const options = menuRef.current?.querySelectorAll<HTMLElement>('[role="menuitemradio"]');
    options?.[index]?.focus();
  }, []);

  const moveActive = useCallback(
    (direction: 1 | -1) => {
      if (categories.length === 0) {
        return;
      }
      const next = (activeIndex + direction + categories.length) % categories.length;
      setActiveIndex(next);
      focusOption(next);
    },
    [activeIndex, categories.length, focusOption],
  );

  const jumpActive = useCallback(
    (index: number) => {
      if (categories.length === 0) {
        return;
      }
      const next = Math.min(categories.length - 1, Math.max(0, index));
      setActiveIndex(next);
      focusOption(next);
    },
    [categories.length, focusOption],
  );

  const choose = useCallback(
    (category: TaskCategorySummary) => {
      onSelectCategory(category.name);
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
    const estimatedHeight = Math.max(OPTION_HEIGHT, categories.length * OPTION_HEIGHT + 10);
    const below = rect.bottom + MENU_GAP;
    const above = rect.top - MENU_GAP - estimatedHeight;
    const top =
      below + estimatedHeight <= window.innerHeight - VIEWPORT_PAD || above < VIEWPORT_PAD
        ? below
        : above;
    setPosition({ left, top, width });
    const selectedIndex = categories.findIndex(
      (category) => category.name === currentCategory,
    );
    const targetIndex = selectedIndex < 0 ? 0 : selectedIndex;
    const options = menuRef.current?.querySelectorAll<HTMLElement>('[role="menuitemradio"]');
    options?.[targetIndex]?.focus();
  }, [categories, currentCategory, open]);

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
          jumpActive(categories.length - 1);
          break;
        case "Tab":
          close(false);
          break;
        default:
          break;
      }
    },
    [categories.length, close, jumpActive, moveActive, open, openMenu],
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
        disabled={categories.length === 0}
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
              {categories.map((category, index) => {
                const selected = category.name === currentCategory;
                return (
                  <button
                    key={category.name}
                    type="button"
                    className="category-picker-option"
                    role="menuitemradio"
                    aria-checked={selected}
                    aria-label={optionLabel(category)}
                    data-active={selected}
                    tabIndex={index === activeIndex ? 0 : -1}
                    onMouseEnter={() => setActiveIndex(index)}
                    onClick={() => choose(category)}
                  >
                    <span className="category-picker-option-name truncate">
                      {category.name}
                    </span>
                    <span className="category-picker-option-count tabular">
                      {category.taskCount}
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
