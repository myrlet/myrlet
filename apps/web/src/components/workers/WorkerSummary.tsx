/**
 * The Worker identity, its Harnesses, and its Slot occupancy.
 *
 * Capacity is the reported `slots` count. Occupancy uses the Hub-authoritative
 * `worker.activeTasks`, while Snapshot Task summaries only supply the Slot
 * assignments that happen to be loaded into the bounded read model.
 */

import { ChevronDown, Laptop } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";

import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { formatProgressCounts, isUnknownCapability } from "../../format";
import { WorkerStatusBadge } from "../StatusBadge";
import { HarnessGlyph, HarnessLabel, harnessName } from "./WorkerInventory";
import { isWorkerOnline, workerLabel } from "../../model/workerPresence";
import { workerCapabilities, workerExecutorKinds, workerSlots } from "../../model/workerInventory";

export interface WorkerSummaryProps {
  readonly worker: WorkerRecord;
  /** Names the summary; the expanded inventory region is labelled by it. */
  readonly headingId: string;
  /** The inventory panel this summary expands. */
  readonly detailsId: string;
  readonly recentFinishes: readonly SnapshotTaskSummary[];
  readonly assignments: readonly SnapshotTaskSummary[];
  readonly expanded: boolean;
  readonly onToggleDetails: (pointer: boolean) => void;
  readonly onSelectTask: (taskId: string) => void;
}

function ordinal(index: number): string {
  return String(index + 1).padStart(2, "0");
}

export function WorkerSummary({
  worker,
  headingId,
  detailsId,
  assignments,
  recentFinishes,
  expanded,
  onToggleDetails,
  onSelectTask,
}: WorkerSummaryProps) {
  const online = isWorkerOnline(worker);
  const capacity = workerSlots(worker);
  const executorKinds = workerExecutorKinds(worker);
  const slotIds = Array.from({ length: capacity }, (_, index) => `slot-${index + 1}`);
  const bySlot = new Map(
    assignments.flatMap((task) =>
      task.slotId !== null ? ([[task.slotId, task] as const]) : [],
    ),
  );
  const activeTasks = worker.activeTasks;
  const available = Math.max(0, capacity - activeTasks);
  const ratio = capacity > 0 && !worker.revoked ? Math.min(1, activeTasks / capacity) : null;
  const rows = slotIds.filter((slotId) => bySlot.has(slotId));
  const unmapped = assignments.filter(
    (task) => task.slotId === null || !slotIds.includes(task.slotId),
  );
  const unloadedActive = Math.max(0, activeTasks - assignments.length);
  const [showAllLabels, setShowAllLabels] = useState(false);
  const capabilityListId = `${detailsId}-capabilities`;
  // A reported name is shown once; the subset the Hub does not list carries the flag.
  const labels = [...new Set([...workerCapabilities(worker), ...worker.unknownCapabilities])].sort();
  const isUnknown = (name: string): boolean =>
    isUnknownCapability(name, worker.unknownCapabilities);
  /* A first accepted Progress report is execution-start evidence, so a claim
     whose Task carries a summary counts as running; the report's own counts
     never speak for a Task that never reported. */
  const running = online
    ? assignments.filter((task) => task.progressSummary !== null).length
    : 0;
  const loadedAssigned = online ? assignments.length - running : 0;
  const canClaim = online && !worker.revoked;
  const workloadSummary = online
    ? [
        running && `${running} running`,
        loadedAssigned && `${loadedAssigned} loaded assigned`,
        unloadedActive &&
          `${unloadedActive} active ${unloadedActive === 1 ? "claim" : "claims"} not loaded`,
        canClaim && `${available} available`,
      ]
        .filter(Boolean)
        .join(" · ")
    : "";
  const firstFree = slotIds.find((slotId) => !bySlot.has(slotId));

  /* Briefly mark a Slot whose Task just finished, until the summary refreshes. */
  const activeSlots = useRef(new Set(assignments.flatMap((task) => (task.slotId ? [task.slotId] : []))));
  const [finishedSlots, setFinishedSlots] = useState<ReadonlySet<string>>(new Set());
  const finishTimers = useRef(new Map<string, number>());
  useEffect(() => {
    const previousSlots = activeSlots.current;
    activeSlots.current = new Set(
      assignments.flatMap((task) => (task.slotId ? [task.slotId] : [])),
    );
    const newlyFinished = recentFinishes.flatMap((task) =>
      task.slotId !== null && previousSlots.has(task.slotId) ? [task.slotId] : [],
    );
    if (!newlyFinished.length || !online) return;
    setFinishedSlots((current) => new Set([...current, ...newlyFinished]));
    for (const slot of newlyFinished) {
      window.clearTimeout(finishTimers.current.get(slot));
      finishTimers.current.set(
        slot,
        window.setTimeout(() => {
          finishTimers.current.delete(slot);
          setFinishedSlots((current) => new Set([...current].filter((id) => id !== slot)));
        }, 1800),
      );
    }
  }, [assignments, recentFinishes, online]);
  useEffect(
    () => () => finishTimers.current.forEach((timer) => window.clearTimeout(timer)),
    [],
  );

  const root = useRef<HTMLDivElement>(null);
  const header = useRef<HTMLButtonElement>(null);
  const previous = useRef<{ online: boolean; events: Map<string, string> } | null>(null);
  useLayoutEffect(() => {
    const events = new Map(
      assignments.flatMap((task) =>
        task.slotId !== null
          ? ([[task.slotId, `${task.id}:${task.executorKind}:${Boolean(task.progressSummary)}`] as const])
          : [],
      ),
    );
    const last = previous.current;
    previous.current = { online, events };
    if (!last || window.matchMedia?.("(prefers-reduced-motion: reduce)").matches) return;
    if (online !== last.online) {
      const el = header.current?.querySelector(".status-badge .connection-dot");
      el?.getAnimations?.().forEach((animation) => animation.cancel());
      el?.animate?.(
        [
          { opacity: 0.35, transform: "scale(.85)" },
          { opacity: 1, transform: "scale(1.24)", offset: 0.45 },
          { opacity: 1, transform: "scale(1)" },
        ],
        { duration: 480, easing: "ease-out" },
      );
    }
    if (!online || !expanded) return;
    root.current?.querySelectorAll<HTMLElement>("[data-assignment-slot]").forEach((row) => {
      const slot = row.dataset.assignmentSlot ?? "";
      if (events.get(slot) !== last.events.get(slot)) {
        const glyph = row.querySelector(".slot-task-meta .slot-harness-glyph");
        glyph?.getAnimations?.().forEach((animation) => animation.cancel());
        glyph?.animate?.(
          [
            { opacity: 0.35, transform: "translateY(3px) scale(.88)" },
            { opacity: 1, transform: "translateY(-1px) scale(1.15)", offset: 0.48 },
            { opacity: 1, transform: "translateY(0) scale(1)" },
          ],
          { duration: 540, easing: "ease-out" },
        );
      }
    });
  }, [online, assignments, expanded]);

  return (
    <>
      <button
        type="button"
        ref={header}
        className="worker-summary-button"
        aria-label={`${workerLabel(worker)} — ${activeTasks}/${capacity} Slots occupied`}
        aria-expanded={expanded}
        aria-controls={detailsId}
        data-worker-id={worker.workerId}
        onClick={(event) => onToggleDetails(event.detail > 0)}
      >
        <span className="worker-host-glyph" aria-hidden="true">
          <Laptop size={21} strokeWidth={1.65} />
        </span>
        <span className="worker-summary-identity">
          <span className="worker-summary-title" id={headingId}>
            <span className="worker-summary-name">{workerLabel(worker)}</span>
            <span className="worker-summary-id">{worker.workerId.slice(-5)}</span>
          </span>
          <WorkerStatusBadge
            online={worker.online}
            revoked={worker.revoked}
            approval={worker.approval}
          />
        </span>
        {!worker.revoked && (
          <span className="worker-summary-harnesses" aria-label="Configured Harnesses">
            {executorKinds.length === 0 ? (
              <span className="worker-summary-placeholder">
                {worker.inventory === null ? "Inventory not reported" : "No Harness configured"}
              </span>
            ) : (
              executorKinds.map((kind) => <HarnessLabel key={kind} kind={kind} />)
            )}
          </span>
        )}
        <span className="worker-occupancy" data-live={online}>
          {worker.revoked ? (
            <span className="occupancy-unavailable">Unavailable</span>
          ) : (
            <>
              {!worker.online && <span className="occupancy-note">Last reported</span>}
              <span className="occupancy-heading">
                <span className="occupancy-value">
                  {activeTasks}
                  <span>/{capacity}</span>
                </span>
                <span className="occupancy-label">Slots occupied</span>
              </span>
              {ratio !== null && (
                <span className="occupancy-scale" aria-hidden="true">
                  <span
                    className="occupancy-fill"
                    style={{ transform: `scaleX(${Math.min(1, ratio)})` }}
                  />
                  {capacity <= 12 && (
                    <span className="occupancy-ticks">
                      {slotIds.map((slotId) => (
                        <i key={slotId} />
                      ))}
                    </span>
                  )}
                </span>
              )}
              {online && (
                <span className="occupancy-note">
                  {capacity === 0 ? "No Slots" : `${available} available`}
                </span>
              )}
            </>
          )}
        </span>
        <ChevronDown className="worker-summary-chevron" size={16} aria-hidden="true" />
      </button>
      <div
        ref={root}
        id={detailsId}
        className="worker-runtime-content"
        data-expanded={expanded}
        inert={!expanded}
        aria-hidden={!expanded}
      >
        <div className="worker-runtime-clip">
          {!worker.revoked && (activeTasks > 0 || (canClaim && available > 0)) && (
            <section className="worker-workload" aria-label="Slot assignments">
              <header className="worker-workload-top">
                <span className="worker-workload-caption">
                  {online ? "Slot assignments" : "Last known slot assignments"}
                </span>
                {workloadSummary && (
                  <span className="worker-workload-summary">{workloadSummary}</span>
                )}
              </header>
              <ol className="worker-task-list">
                {rows.map((slotId) => {
                  const task = bySlot.get(slotId)!;
                  const summary = task.progressSummary;
                  const progressText = summary === null ? null : formatProgressCounts(summary);
                  const activity = !online
                    ? "last-reported"
                    : summary !== null
                      ? "running"
                      : "assigned";
                  const activityText =
                    activity === "running"
                      ? "Running"
                      : activity === "assigned"
                        ? "Assigned"
                        : "Last reported";
                  return (
                    <li key={slotId} data-assignment-slot={slotId}>
                      <span className="slot-ordinal">{ordinal(slotIds.indexOf(slotId))}</span>
                      <div className="slot-task-content">
                        <span className="slot-task-heading">
                          <button
                            type="button"
                            className="slot-task-title slot-task-link"
                            onClick={() => onSelectTask(task.id)}
                          >
                            {task.title}
                          </button>
                          <span className="slot-activity" data-state={activity}>
                            <i aria-hidden="true" />
                            {activityText}
                          </span>
                        </span>
                        <span className="slot-task-meta">
                          {task.executorKind && (
                            <span
                              className="slot-harness-glyph"
                              data-kind={task.executorKind}
                              aria-hidden="true"
                            >
                              <HarnessGlyph kind={task.executorKind} />
                            </span>
                          )}
                          {task.executorKind && (
                            <>
                              <span>{harnessName(task.executorKind)}</span>
                              <span aria-hidden="true">·</span>
                            </>
                          )}
                          <span
                            className="slot-task-note tabular"
                            title={
                              progressText === null
                                ? "No Progress reported for this claim"
                                : `Harness Progress: ${progressText} steps resolved`
                            }
                          >
                            {progressText ?? "No Progress"}
                          </span>
                        </span>
                      </div>
                    </li>
                  );
                })}
                {firstFree !== undefined &&
                  canClaim &&
                  rows.length < capacity &&
                  unloadedActive === 0 && (
                  <li className="slot-empty-row">
                    <span className="slot-ordinal">
                      {available === 1 ? ordinal(capacity - available) : ""}
                    </span>
                    <span
                      className="slot-activity"
                      data-state={finishedSlots.has(firstFree) ? "ended" : "available"}
                    >
                      <i aria-hidden="true" />
                      {finishedSlots.has(firstFree)
                        ? "Handling ended"
                        : available === 1
                          ? "Available"
                          : `${available} slots available`}
                    </span>
                  </li>
                )}
                {unmapped.map((task) => (
                  <li key={task.id}>
                    <span className="slot-ordinal">Unmapped</span>
                    <div className="slot-task-content">
                      <button
                        type="button"
                        className="slot-task-title slot-task-link"
                        onClick={() => onSelectTask(task.id)}
                      >
                        {task.title}
                      </button>
                    </div>
                  </li>
                ))}
              </ol>
            </section>
          )}
          <div className="worker-capabilities">
            <header className="worker-workload-top">
              <span className="worker-summary-backend-label">Capabilities</span>
              <span className="worker-workload-summary">{labels.length} total</span>
            </header>
            {labels.length > 0 ? (
              <div className="worker-capabilities-line">
                <ul id={capabilityListId} aria-label="Reported capabilities">
                  {(showAllLabels ? labels : labels.slice(0, 4)).map((label) => {
                    const unknown = isUnknown(label);
                    return (
                      <li key={label} data-unknown={unknown ? "true" : undefined}>
                        {label}
                        {unknown ? <span className="capability-flag">unknown</span> : null}
                      </li>
                    );
                  })}
                </ul>
                {labels.length > 4 && (
                  <button
                    type="button"
                    className="worker-capabilities-more"
                    aria-controls={capabilityListId}
                    aria-expanded={showAllLabels}
                    onClick={() => setShowAllLabels(!showAllLabels)}
                  >
                    {showAllLabels ? "Show less" : `+${labels.length - 4} more`}
                  </button>
                )}
              </div>
            ) : (
              <span>None reported</span>
            )}
          </div>
        </div>
      </div>
    </>
  );
}
