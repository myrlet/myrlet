import { useMemo } from "react";
import { DropdownMenu, MenuRadioGroup, MenuRadio } from "../shared/ui/DropdownMenu";
import { Check, ChevronDown } from "lucide-react";

import { ALL_TASKS } from "../model/taskSpaces";
import type { TaskSpaceSummary } from "../model/taskSpaces";

/** One row in the menu: the reserved "All Tasks" scope plus each Space. */
interface SpaceOption {
  readonly value: string;
  readonly name: string;
  readonly taskCount: number;
}

export interface SpacePickerProps {
  readonly spaces: readonly TaskSpaceSummary[];
  readonly currentSpace: string | null;
  /** Every loaded Task, so `All Tasks` states its own honest count. */
  readonly matchingCount?: number;
  readonly tasksTruncated?: boolean;
  readonly totalTaskCount: number;
  readonly onSelectSpace: (space: string) => void;
}

function optionLabel(option: SpaceOption): string {
  return `${option.name}, ${option.taskCount} ${option.taskCount === 1 ? "task" : "tasks"}`;
}

export function SpacePicker({
  spaces,
  currentSpace,
  totalTaskCount,
  matchingCount,
  tasksTruncated,
  onSelectSpace,
}: SpacePickerProps) {
  const options = useMemo<readonly SpaceOption[]>(
    () => [
      { value: ALL_TASKS, name: "All Tasks", taskCount: totalTaskCount },
      ...spaces.map((space) => ({
        value: space.id,
        name: space.name,
        taskCount: space.taskCount,
      })),
    ],
    [spaces, totalTaskCount],
  );
  const current = options.find((option) => option.value === currentSpace) ?? null;

  const visibleCount = matchingCount ?? current?.taskCount ?? 0;
  const countHint = `${visibleCount} matching${tasksTruncated ? " in the loaded snapshot" : ""}`;
  return (
    <div className="space-picker">
      <DropdownMenu
        label="Space"
        className="space-picker-menu min-w-[220px]"
        align="start"
        trigger={
          <button
            type="button"
            className="space-picker-trigger"
            aria-label={
              current === null
                ? "Space: none. Choose Space"
                : `Space: ${current.name}, ${visibleCount} ${visibleCount === 1 ? "task" : "tasks"}. Choose Space`
            }
            title={current === null ? "No Spaces" : `Space: ${current.name} · ${countHint}`}
            disabled={options.length === 0}
          >
            <span className="space-picker-kicker">Space</span>
            <span className="space-picker-value truncate">{current?.name ?? "None"}</span>
            {current === null ? null : <span className="space-picker-count tabular">{visibleCount}</span>}
            <ChevronDown size={12} aria-hidden="true" className="space-picker-chevron" />
          </button>
        }
      >
        <MenuRadioGroup value={currentSpace ?? ""} onValueChange={onSelectSpace}>
          {options.map((option) => (
            <MenuRadio
              key={option.value}
              closeOnClick
              className="space-picker-option w-full"
              value={option.value}
              aria-label={optionLabel(option)}
              data-active={currentSpace === option.value}
              data-all={option.value === ALL_TASKS || undefined}
            >
              <span className="space-picker-check" aria-hidden>
                {currentSpace === option.value && <Check size={12} />}
              </span>
              <span className="space-picker-option-name truncate" title={option.name}>
                {option.name}
              </span>
              <span className="space-picker-option-count tabular">{option.taskCount}</span>
            </MenuRadio>
          ))}
        </MenuRadioGroup>
      </DropdownMenu>
    </div>
  );
}
