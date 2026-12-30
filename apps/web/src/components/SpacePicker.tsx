import { useMemo, type ReactElement } from "react";
import { DropdownMenu, MenuRadioGroup, MenuRadio } from "../shared/ui/DropdownMenu";
import { useDispatchSelector } from "../state/DispatchContext";
import { useCardFactsSelector } from "../state/TaskCardFacts";
import { holdsClaim } from "../model/taskState";
import { Check, ChevronDown, CircleHelp, Play, TriangleAlert } from "lucide-react";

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
  /** Metrics needs a concrete Space; its trigger reuses this menu without All Tasks. */
  readonly metricsTrigger?: ReactElement;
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

type Signals = { pending: number; running: number; alerts: number };

function hint(s?: Signals) {
  if (!s) return "";
  const text = [s.pending && `${s.pending} pending decision${s.pending === 1 ? "" : "s"}`, s.running && `${s.running} running`,
    s.alerts && `${s.alerts} alert${s.alerts === 1 ? "" : "s"} (failed or offline claim)`].filter(Boolean).join(", ");
  return text ? ` Loaded tasks: ${text}.` : "";
}

function SignalsRow({ value, compact = false }: { value?: Signals; compact?: boolean }) {
  if (!value || !hint(value)) return null;
  return <span className="space-signals" aria-hidden title={hint(value)}>
    {!!value.pending && <span data-kind="pending"><CircleHelp size={13} />{!compact && value.pending}</span>}
    {!!value.running && <span data-kind="running"><Play size={12} />{!compact && value.running}</span>}
    {!!value.alerts && <span data-kind="alert"><TriangleAlert size={13} />{!compact && value.alerts}</span>}
  </span>;
}

export function SpacePicker({
  spaces,
  currentSpace,
  totalTaskCount,
  matchingCount,
  tasksTruncated,
  onSelectSpace,
  metricsTrigger,
}: SpacePickerProps) {
  const tasks = useDispatchSelector((s) => s.tasks);
  const connected = useDispatchSelector((s) => s.connected);
  const inboxSummaryByTask = useCardFactsSelector((s) => s.inboxSummaryByTask);
  const signals = useMemo(() => {
    const map = new Map<string, Signals>();
    for (const task of tasks) {
      const pending = inboxSummaryByTask.get(task.id)?.pendingDecisionCount ?? 0;
      const offline = holdsClaim(task) && !task.workerOnline;
      for (const key of [ALL_TASKS, task.spaceId]) {
        const s = map.get(key) ?? { pending: 0, running: 0, alerts: 0 };
        s.pending += pending;
        if (task.archivedAtMs == null) {
          if (task.status === "running" && !offline && connected) s.running++;
          if (task.status === "failed" || offline) s.alerts++;
        }
        map.set(key, s);
      }
    }
    return map;
  }, [tasks, connected, inboxSummaryByTask]);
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

  const currentSignals = current ? signals.get(current.value) : undefined;
  const visibleCount = matchingCount ?? current?.taskCount ?? 0;
  const countHint = `${visibleCount} matching${tasksTruncated ? " in the loaded snapshot" : ""}`;
  const menu = (
    <DropdownMenu
      label={metricsTrigger ? "Choose a Space for Metrics" : "Space"}
      className="space-picker-menu min-w-[220px]"
      align={metricsTrigger ? "end" : "start"}
      trigger={metricsTrigger ?? (
        <button
          type="button"
          className="space-picker-trigger"
          aria-label={
            current === null
              ? "Space: none. Choose Space"
              : `Space: ${current.name}, ${visibleCount} ${visibleCount === 1 ? "task" : "tasks"}. Choose Space${hint(currentSignals)}`
          }
          title={current === null ? "Choose Space" : `Space: ${current.name} · ${countHint}${hint(currentSignals)}`}
        >
          <span className="space-picker-value truncate">{current?.name ?? "Choose Space"}</span>
          {current === null ? null : <span className="space-picker-count tabular">{visibleCount}</span>}
          <SignalsRow value={currentSignals} compact />
          <ChevronDown size={12} aria-hidden="true" className="space-picker-chevron" />
        </button>
      )}
    >
      {metricsTrigger && <div className="space-picker-purpose">
        {spaces.length ? "Choose a Space for Metrics" : "No Spaces loaded for Metrics"}
      </div>}
      <MenuRadioGroup value={currentSpace} onValueChange={onSelectSpace}>
        {(metricsTrigger ? options.slice(1) : options).map((option) => (
          <MenuRadio
            key={option.value}
            closeOnClick
            className="space-picker-option w-full"
            value={option.value}
            aria-label={optionLabel(option) + hint(signals.get(option.value))}
            data-active={currentSpace === option.value}
            data-all={option.value === ALL_TASKS || undefined}
          >
            <span className="space-picker-check" aria-hidden>
              {currentSpace === option.value && <Check size={12} />}
            </span>
            <span className="space-picker-option-name" title={option.name}>
              {option.name}
            </span>
            <span className="space-picker-option-count tabular">
              <SignalsRow value={signals.get(option.value)} />{option.taskCount}
            </span>
          </MenuRadio>
        ))}
      </MenuRadioGroup>
    </DropdownMenu>
  );
  return metricsTrigger ? menu : <div className="space-picker">{menu}</div>;
}
