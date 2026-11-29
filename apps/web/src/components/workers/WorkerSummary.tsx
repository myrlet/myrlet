/**
 * The Worker identity and its Harnesses from enabled, applied Slots.
 */

import { Box, ChevronDown, Laptop, Monitor, Server } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";

import type { SlotInventory, SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { WorkerStatusBadge } from "../StatusBadge";
import { HarnessGlyph, HarnessLabel, harnessName } from "./WorkerInventory";
import { isWorkerOnline } from "../../model/workerPresence";
import { workerCapabilities } from "./workerCapabilities";
import { workerPlatform } from "./workerFilters";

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
  /** Slots from the applied configuration; `null` means no applied configuration is available. */
  readonly appliedSlots: readonly SlotInventory[] | null;
  /** The applied Slots are being read. */
  readonly loading: boolean;
  /** The applied Slots could not be read. */
  readonly unavailable: boolean;
}

export function WorkerSummary({
  worker,
  headingId,
  detailsId,
  assignments,
  recentFinishes,
  expanded,
  onToggleDetails,
  appliedSlots,
  loading,
  unavailable,
}: WorkerSummaryProps) {
  const host = worker.host;
  const name = host ? `${workerPlatform(host.os)} worker` : "Worker";
  const visibleSlots = worker.revoked || unavailable ? null : appliedSlots;
  const enabledSlots = visibleSlots?.filter((slot) => slot.enabled) ?? [];
  const kinds = [...new Set(enabledSlots.flatMap((slot) => slot.executors.map((executor) => executor.kind)))];

  const harnessPlaceholder = loading ? "Loading inventory…"
    : unavailable ? "Inventory unavailable"
    : appliedSlots === null ? "No applied inventory"
    : kinds.length === 0 ? "No Harness configured in enabled Slots"
    : null;

  const labels = visibleSlots ? [...workerCapabilities(visibleSlots).keys()].sort() : [];
  const capacity = appliedSlots?.filter((slot) => slot.enabled).length ?? 0;
  const occupied = worker.activeDeliveries;
  const known = !loading && !unavailable && appliedSlots !== null;
  const online = isWorkerOnline(worker);
  const canClaim = online && !worker.configurationPending;
  const appliedRows = appliedSlots ?? [];
  const bySlot = new Map(assignments.flatMap(task => task.currentDelivery ? [[task.currentDelivery.slotId, task] as const] : []));
  const occupiedEnabled = appliedRows.filter(slot => slot.enabled && bySlot.has(slot.slotId)).length;
  const unmappedCount = Math.max(0, occupied - bySlot.size);
  const available = Math.max(0, capacity - occupiedEnabled - unmappedCount);
  const ratio = known && capacity > 0 && !worker.revoked ? occupied / capacity : null;
  const HostIcon = host?.deploymentMode === "container" ? Box : host?.os === "linux" ? Server : host?.os === "windows" ? Monitor : Laptop;
  const rows = appliedRows.filter(slot => slot.enabled || bySlot.has(slot.slotId));
  const unmapped = assignments.filter((task) => !rows.some((slot) => slot.slotId === task.currentDelivery?.slotId));
  const [showAllLabels, setShowAllLabels] = useState(false);
  const capabilityListId = `${detailsId}-capabilities`;
  const running = online ? assignments.filter(task => task.currentDelivery?.progress?.firstReceivedAtMs != null).length : 0;
  const assigned = online ? assignments.length - running : 0;
  const workloadSummary = online ? [running && `${running} running`, assigned && `${assigned} assigned`, canClaim && known && `${available} available`].filter(Boolean).join(" · ") : "";
  const incomplete = occupied > assignments.length;
  const firstFree = rows.find(slot => slot.enabled && !bySlot.has(slot.slotId));
  const activeIds = useRef(new Set(assignments.map(task => task.currentDelivery?.id)));
  const [finishedSlots,setFinishedSlots] = useState<ReadonlySet<string>>(new Set());
  const finishTimers = useRef(new Map<string, number>());
  useEffect(() => {
    const previousIds = activeIds.current;
    activeIds.current = new Set(assignments.map(task => task.currentDelivery?.id));
    const newlyFinished = recentFinishes.flatMap(task => {
      const delivery = task.currentDelivery;
      return delivery && previousIds.has(delivery.id) ? [delivery.slotId] : [];
    });
    if (!newlyFinished.length || !online) return;
    setFinishedSlots(current => new Set([...current, ...newlyFinished]));
    for (const slot of newlyFinished) {
      window.clearTimeout(finishTimers.current.get(slot));
      finishTimers.current.set(slot, window.setTimeout(() => {
        finishTimers.current.delete(slot);
        setFinishedSlots(current => new Set([...current].filter(id => id !== slot)));
      }, 1800));
    }
  }, [assignments, recentFinishes, online]);
  useEffect(() => () => finishTimers.current.forEach(timer => window.clearTimeout(timer)), []);

  const root = useRef<HTMLDivElement>(null);
  const header = useRef<HTMLButtonElement>(null);
  const previous = useRef<{online:boolean; events: Map<string,string>} | null>(null);
  useLayoutEffect(() => {
    const events = new Map(assignments.map(task => [task.currentDelivery!.slotId,
      `${task.currentDelivery!.id}:${task.currentDelivery!.executorId}:${Boolean(task.currentDelivery!.progress)}`]));
    const last = previous.current;
    previous.current = {online,events};
    if (!last || window.matchMedia?.("(prefers-reduced-motion: reduce)").matches) return;
    if (online !== last.online) {
      const el = header.current?.querySelector('.status-badge .connection-dot');
      el?.getAnimations?.().forEach(animation => animation.cancel());
      el?.animate?.([{opacity:.35, transform:'scale(.85)'},{opacity:1, transform:'scale(1.24)',offset:.45},{opacity:1,transform:'scale(1)'}],{duration:480,easing:'ease-out'});
    }
    if (!online || !expanded) return;
    root.current?.querySelectorAll<HTMLElement>('[data-assignment-slot]').forEach(row => {
      const slot = row.dataset.assignmentSlot!;
      if (events.get(slot) !== last.events.get(slot)) {
        const glyph = row.querySelector('.slot-task-meta .slot-harness-glyph');
        glyph?.getAnimations?.().forEach(animation => animation.cancel());
        glyph?.animate?.([
          {opacity:.35,transform:'translateY(3px) scale(.88)'},
          {opacity:1,transform:'translateY(-1px) scale(1.15)',offset:.48},
          {opacity:1,transform:'translateY(0) scale(1)'},
        ], {duration:540,easing:'ease-out'});
      }
    });
  }, [online,assignments,expanded]);
  return (
    <>
      <button
        type="button"
        ref={header} className="worker-summary-button"
        aria-expanded={expanded}
        aria-controls={detailsId}
        data-worker-id={worker.workerId}
        onClick={e => onToggleDetails(e.detail > 0)}
      >
        <span className="worker-host-glyph" aria-hidden="true"><HostIcon size={21} strokeWidth={1.65}/></span>
        <span className="worker-summary-identity">
          <span className="worker-summary-title" id={headingId}>
            <span className="worker-summary-name" title={host ? `Host OS: ${workerPlatform(host.os)}` : undefined}>{name}</span>
            <span className="worker-summary-id">{worker.workerId.slice(-5)}</span>
          </span>
          <WorkerStatusBadge
            online={worker.online}
            revoked={worker.revoked}
            approval={worker.approval}
          />
        </span>
        {!worker.revoked && (
          <span className="worker-summary-harnesses" aria-label="Execution backends">
            {harnessPlaceholder !== null ? (
              <span className="worker-summary-placeholder">{harnessPlaceholder}</span>
            ) : (
              kinds.map((kind) => <HarnessLabel key={kind} kind={kind} />)
            )}
          </span>
        )}
        <span className="worker-occupancy" data-live={online}>
          {worker.revoked ? <span className="occupancy-unavailable">Unavailable</span> : <>
            {!worker.online && <span className="occupancy-note">Last reported</span>}
            <span className="occupancy-heading"><span className="occupancy-value">{occupied}<span>/{known ? capacity : "—"}</span></span>
              <span className="occupancy-label">Slots occupied</span></span>
            {ratio !== null && <span className="occupancy-scale" aria-hidden="true">
              <span className="occupancy-fill" style={{ transform: `scaleX(${Math.min(1,ratio)})` }} />
              {capacity <= 12 && <span className="occupancy-ticks">{Array.from({length:capacity}, (_, i) => <i key={i} />)}</span>}
            </span>}
            {online && <span className="occupancy-note">{worker.configurationPending ? "Review pending" : known ? `${available} available` : "Capacity unknown"}</span>}
          </>}

        </span>
        <ChevronDown className="worker-summary-chevron" size={16} aria-hidden="true" />
      </button>
      <div ref={root} id={detailsId} className="worker-runtime-content" data-expanded={expanded} inert={!expanded} aria-hidden={!expanded}><div className="worker-runtime-clip">
      {!worker.revoked && (occupied > 0 || (canClaim && known && available > 0)) && (
        <section className="worker-workload" aria-label="Slot assignments">
          <header className="worker-workload-top">
            <span className="worker-workload-caption">{online ? "Slot assignments" : "Last known slot assignments"}</span>
            {workloadSummary && <span className="worker-workload-summary">{workloadSummary}</span>}
          </header>
          <ol className="worker-task-list">
            {rows.map((slot, index) => {
              const task = bySlot.get(slot.slotId);
              if (!task) {
                if (!slot.enabled || !canClaim || !known || incomplete || firstFree !== slot) return null;
                const justEnded = finishedSlots.has(slot.slotId);
                return <li key={slot.slotId} className="slot-empty-row">
                  <span className="slot-ordinal">{available === 1 ? String(index + 1).padStart(2, "0") : ""}</span>
                  <span className="slot-activity" data-state={justEnded ? "ended" : "available"}><i aria-hidden="true"/>{justEnded ? "Handling ended" : available === 1 ? "Available" : `${available} slots available`}</span>
                </li>;
              }
              const delivery = task.currentDelivery;
              const activity = !online ? "last-reported" : delivery?.progress?.firstReceivedAtMs != null ? "running" : "assigned";
              const activityText = activity === "running" ? "Running" : activity === "assigned" ? "Assigned" : "Last reported";
              const executor = slot.executors.find(({ id }) => id === delivery?.executorId);
              return (
                <li key={slot.slotId} data-assignment-slot={slot.slotId}>
                  <span className="slot-ordinal">{String(index + 1).padStart(2, "0")}</span>
                  <div className="slot-task-content">
                    <span className="slot-task-heading">
                      <span className="slot-task-title">{task.title}</span>
                      <span className="slot-activity" data-state={activity}><i aria-hidden="true"/>{activityText}</span>
                    </span>
                    <span className="slot-task-meta">
                      {executor && <span className="slot-harness-glyph" data-kind={executor.kind} aria-hidden="true"><HarnessGlyph kind={executor.kind}/></span>}
                      {(executor || delivery?.executorId) && <><span>{executor ? harnessName(executor.kind) : delivery?.executorId}</span><span aria-hidden="true">·</span></>}
                      <span>{delivery?.progress?.text ?? task.category}</span>
                    </span>
                  </div>
                </li>
              );
            })}
            {unmapped.map((task) => <li key={task.id}>
              <span className="slot-ordinal">Unmapped</span>
              <div className="slot-task-content"><span className="slot-task-title">{task.title}</span></div>
            </li>)}
          </ol>
          {incomplete && <span>{occupied - assignments.length} more assignments · task details unavailable</span>}
        </section>
      )}
      {visibleSlots && (
        <div className="worker-capabilities">
          <header className="worker-workload-top"><span className="worker-summary-backend-label">Capabilities</span>
            <span className="worker-workload-summary">{labels.length} total</span></header>
          {labels.length ? (
            <div className="worker-capabilities-line">
              <ul id={capabilityListId} aria-label="Configured capabilities">
                {(showAllLabels ? labels : labels.slice(0, 4)).map(label => <li key={label}>{label}</li>)}
              </ul>
              {labels.length > 4 && <button type="button" className="worker-capabilities-more" aria-controls={capabilityListId} aria-expanded={showAllLabels}
                onClick={() => setShowAllLabels(!showAllLabels)}>{showAllLabels ? "Show less" : `+${labels.length - 4} more`}</button>}
            </div>
          ) : <span>None configured</span>}
        </div>
      )}
      </div></div>
    </>
  );
}
