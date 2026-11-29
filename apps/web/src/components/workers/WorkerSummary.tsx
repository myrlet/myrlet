/**
 * The Worker identity and its Harnesses from enabled, applied Slots.
 */

import { ChevronDown, TriangleAlert } from "lucide-react";

import type { SlotInventory, WorkerRecord } from "../../api/types";
import { CAPABILITY_STATE_LABELS } from "../../format";
import { WorkerStatusBadge } from "../StatusBadge";
import { CapabilityDiagnostic, HarnessLabel } from "./WorkerInventory";
import { workerPlatform } from "./workerFilters";

export interface WorkerSummaryProps {
  readonly worker: WorkerRecord;
  /** Names the summary; the expanded inventory region is labelled by it. */
  readonly headingId: string;
  /** The inventory panel this summary expands. */
  readonly inventoryId: string;
  readonly expanded: boolean;
  readonly onToggleInventory: () => void;
  /** Slots from the applied configuration; `null` means no applied configuration is available. */
  readonly appliedSlots: readonly SlotInventory[] | null;
  /** The applied Slots are being read. */
  readonly loading: boolean;
  /** The applied Slots could not be read. */
  readonly unavailable: boolean;
}

function plural(count: number, singular: string, pluralForm: string): string {
  return `${count} ${count === 1 ? singular : pluralForm}`;
}

export function WorkerSummary({
  worker,
  headingId,
  inventoryId,
  expanded,
  onToggleInventory,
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

  const exceptions = new Map<string, SlotInventory["capabilities"][number]>();
  for (const slot of visibleSlots ?? []) {
    for (const capability of slot.capabilities) {
      if (capability.state !== "available") {
        exceptions.set(`${capability.state}:${capability.name}`, capability);
      }
    }
  }
  const alerts = [...exceptions.values()];
  const alertCounts = (["degraded", "unavailable"] as const)
    .map((state) => ({ state, count: alerts.filter((item) => item.state === state).length }))
    .filter((entry) => entry.count > 0);
  const slotSummary = visibleSlots === null ? null : plural(enabledSlots.length, "enabled Slot", "enabled Slots");

  return (
    <>
      <button
        type="button"
        className="worker-summary-button"
        aria-expanded={expanded}
        aria-controls={inventoryId}
        data-worker-id={worker.workerId}
        onClick={onToggleInventory}
      >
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
          <span className="worker-summary-harnesses">
            <span className="worker-summary-backend-label">Execution backends</span>
            {harnessPlaceholder !== null ? (
              <span className="worker-summary-placeholder">{harnessPlaceholder}</span>
            ) : (
              kinds.map((kind) => <HarnessLabel key={kind} kind={kind} />)
            )}
          </span>
        )}
        <span className="worker-summary-meta">
          {slotSummary && (
            <span className="worker-summary-slot-count">{slotSummary}</span>
          )}
          <span className="worker-summary-deliveries">
            {plural(worker.activeDeliveries, "active Delivery", "active Deliveries")}
          </span>
        </span>
        <ChevronDown className="worker-summary-chevron" size={16} aria-hidden="true" />
      </button>
      {alerts.length > 0 && (
        <details className="worker-capability-alerts">
          <summary className="worker-summary-warning">
            <TriangleAlert size={12} aria-hidden="true" />
            <span className="visually-hidden">Capability alerts </span>
            <span className="worker-summary-warning-states">
              {alertCounts.map(({ state, count }) => (
                <span key={state} data-state={state}>
                  {count} {CAPABILITY_STATE_LABELS[state]}
                </span>
              ))}
            </span>
          </summary>
          {alerts.map((item) => <CapabilityDiagnostic key={`${item.state}:${item.name}`} capability={item} slots={visibleSlots ?? []} />)}
        </details>
      )}
    </>
  );
}
