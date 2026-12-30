import { ArrowUpRight, ChartNoAxesColumn, Server } from "lucide-react";
import { useRef } from "react";
import { Button } from "../../shared/ui/Button";
import { Popover, PopoverClose } from "../../shared/ui/Popover";
import type { SnapshotTaskSummary } from "../../api/types";
import { useDispatchFacts } from "../../state/DispatchContext";
import { useTaskCardFacts } from "../../state/TaskCardFacts";
import { liveActiveMs, type Sample, type slotMix } from "../../model/dispatch";
import { useTaskClock } from "../../state/TaskClockContext";

/** Time is summed per execution. Cancelled work has no reliable end in older snapshots. */
export function scopeTelemetry(
  tasks: readonly SnapshotTaskSummary[],
  now: number,
  observations?: ReadonlyMap<string, Sample>,
  factsById?: ReadonlyMap<string, { readonly failed?: boolean; readonly updatedAtMs: number } | null>,
) {
  let active = 0, wall = 0, read = 0, input = 0, done = 0, failed = 0, total = 0;
  for (const task of tasks) {
    if (task.status === "draft") continue;
    total++;
    const facts = factsById?.get(task.id);
    const isFailed = task.status === "failed" || (task.status === "finished" && Boolean(facts?.failed && facts.updatedAtMs >= task.updatedAtMs));
    if (isFailed) failed++;
    else if (task.status === "finished") done++;
    const { usage } = task.rounds;
    const activeMs = liveActiveMs(task, observations?.get(task.id), now);
    if (usage?.inputTokens != null && usage.cacheReadTokens != null) {
      read += usage.cacheReadTokens;
      input += usage.inputTokens + usage.cacheReadTokens + (usage.cacheWriteTokens ?? 0);
    }
    const end = task.status === "finished" || task.status === "cancelled" || task.status === "failed" ? task.finishedAtMs : now;
    if (end == null || end < task.createdAtMs + activeMs) continue;
    wall += end - task.createdAtMs;
    active += activeMs;
  }
  return { done, failed, total, active: wall ? active / wall : null, cache: input ? read / input : null };
}

function SlotTicks({ mix }: { mix: ReturnType<typeof slotMix> }) {
  if (!mix.slots) return null;
  return <span className="telemetry-slot-grid" data-grouped={mix.slots > 16 || undefined} aria-hidden="true">
    {(["running", "idle", "other", "free"] as const).map(state => mix[state] > 0 && (mix.slots <= 16
      ? Array.from({ length: mix[state] }, (_, i) => <i key={`${state}-${i}`} data-state={state} />)
      : <i key={state} data-state={state} style={{ flex: mix[state] }} />))}
  </span>;
}

interface TelemetryProps {
  readonly mix: ReturnType<typeof slotMix>;
  readonly tasks: readonly SnapshotTaskSummary[];
  readonly scope: string;
  readonly stale: boolean;
  readonly workerSummary?: string;
  readonly workerAriaSummary?: string;
  readonly workerState?: "online" | "offline" | "unknown";
  readonly workerTooltip?: string;
  readonly onManageWorkers?: () => void;
}

export function TelemetryRibbon(props: TelemetryProps) {
  const trigger = useRef<HTMLButtonElement>(null);
  const { mix, stale, workerSummary, workerAriaSummary, workerState, workerTooltip } = props;
  const slots = mix.slots ? `${mix.occupied}/${mix.slots} slots` : "Slots —";
  const ariaWorker = workerAriaSummary ?? workerSummary;
  const ariaLabel = ariaWorker
    ? `Workspace statistics · ${slots} · ${ariaWorker}${stale ? " · Last reported" : ""}`
    : `Workspace statistics · ${slots}${stale ? " · Last reported" : ""}`;
  return (
    <Popover label="Workspace statistics" className="telemetry-panel" trigger={
      <button ref={trigger} type="button" className="telemetry-trigger tabular" title={workerTooltip ?? "Workspace statistics"}
        aria-label={ariaLabel}>
        {workerSummary ? (
          <>
            <span className="connection-dot" data-state={workerState ?? "unknown"} />
            <Server className="fleet-trigger-icon" size={13} aria-hidden />
            <span>{workerSummary}</span>
            {mix.slots > 0 && <span className="text-muted">· {slots}</span>}
          </>
        ) : (
          <>
            <ChartNoAxesColumn size={16} aria-hidden />
            <span>{slots}</span>
          </>
        )}
      </button>
    }>
      <TelemetryDetails {...props} onManageWorkers={props.onManageWorkers && (() => {
        // The workbench must capture a stable opener, not the disappearing action.
        trigger.current?.focus({ preventScroll: true });
        props.onManageWorkers?.();
      })} />
    </Popover>
  );
}

// Only compute time and usage totals while the operator is reading them.
function TelemetryDetails({ mix, tasks, scope, stale, onManageWorkers }: TelemetryProps) {
  const { factsById } = useTaskCardFacts();
  const { done, failed, total, active, cache } = scopeTelemetry(tasks, useTaskClock(), useDispatchFacts().observations, factsById);
  return <>
    {stale && <p className="telemetry-stale">Showing last reported data</p>}
    <section>
      <div className="flex items-center justify-between gap-3">
        <h2 className="whitespace-nowrap">All schedulable Workers</h2>
        {onManageWorkers && (
          <PopoverClose render={<Button size="sm" variant="ghost" className="whitespace-nowrap" />} onClick={onManageWorkers}>
            Manage workers <ArrowUpRight size={12} aria-hidden />
          </PopoverClose>
        )}
      </div>
      {mix.slots ? <>
        <div className="telemetry-item">Slots occupied <SlotTicks mix={mix} /><strong>{mix.occupied}/{mix.slots}</strong></div>
        <p>{mix.label}</p>
      </> : <p>Slot capacity unavailable</p>}
    </section>
    <section>
      <h2>{scope}</h2>
      <div className="telemetry-item">Finished
        {total > 0 && <svg width="16" height="16" viewBox="0 0 18 18" className="telemetry-ring" aria-hidden>
          <circle cx="9" cy="9" r="7" stroke="var(--border-default)" />
          <circle cx="9" cy="9" r="7" pathLength="100" stroke="var(--status-online-fg)" strokeDasharray={`${100 * done / total} 100`} transform="rotate(-90 9 9)" />
        </svg>}
        <strong>{total ? `${done}/${total}` : "—"}</strong>
      </div>
      {failed > 0 && (
        <div className="telemetry-item">
          Failed <strong>{failed}</strong>
        </div>
      )}
      <div className="telemetry-item" title="Measured Round active time divided by total Task wall time, including queue and idle waits">
        Active time
        {active != null && <span className="telemetry-split" aria-hidden><i style={{ width: `${active * 100}%` }} /></span>}
        <strong>{active == null ? "—" : `${Math.round(active * 100)}%`}</strong>
      </div>
      <div className="telemetry-item" title="Cache reads divided by reported input, including cache writes">
        Cache reads <strong>{cache == null ? "—" : `${Math.round(cache * 100)}%`}</strong>
      </div>
      <p>Loaded executions, excluding drafts</p>
    </section>
  </>;
}
