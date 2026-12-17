import { WorkerMark } from "./WorkerMark";
import { Tooltip } from "../../shared/ui/Tooltip";
import { ArrowUpRight, Cpu, HardDrive, MemoryStick } from "lucide-react";
import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { formatBytes, formatCores, metricScopeLabel, ratioPercent } from "../../model/workerMetrics";
import { isWorkerOnline, isWorkerSchedulable, workerLabel } from "../../model/workerPresence";
import { workerOsFamily } from "../../model/workerInventory";
import { HarnessGlyph, harnessName } from "./WorkerInventory";
import { SlotBar } from "./SlotBar";
import { shortWorkerId, workerState } from "./workerFilters";

export function WorkerLaneHeader({ worker, claims, onSelect }: {
  worker: WorkerRecord;
  claims: readonly SnapshotTaskSummary[];
  onSelect: () => void;
}) {
  const online = isWorkerOnline(worker);
  const schedulable = isWorkerSchedulable(worker);
  const latest = online ? worker.metrics.latest : null;
  const slots = worker.inventory?.slots;
  const free = slots == null ? null : Math.max(0, slots - worker.activeTasks);
  const backends = [...new Set(worker.inventory?.executors.map((e) => e.kind))];
  const occupancy = !schedulable
    ? workerState(worker)
    : slots == null
      ? worker.activeTasks > 0
        ? `${worker.activeTasks} active · capacity unreported`
        : "Capacity unreported"
      : worker.activeTasks > slots
        ? `${worker.activeTasks}/${slots} occupied`
        : `${worker.activeTasks}/${slots} ${slots === 1 ? "slot" : "slots"}`;
  const freeLabel = schedulable && free !== null
    ? free === 0
      ? worker.activeTasks <= (slots ?? 0)
        ? "Full"
        : null
      : `${free} free`
    : !schedulable && slots != null
      ? `${slots} ${slots === 1 ? "slot" : "slots"} last reported`
      : null;
  const statuses = ["running", "idle", "starting", "closing"].flatMap((status) => {
    const count = claims.filter((task) => task.status === status).length;
    return count ? [{ status, label: `${count} ${status}` }] : [];
  });
  const statusSummary = statuses.map((item) => item.label).join(" · ");
  const percent = latest && ratioPercent(latest.cpu.usageCores, latest.cpu.capacityCores);
  const cpu = percent != null ? `${percent}%` : latest?.cpu.usageCores != null ? formatCores(latest.cpu.usageCores) : null;
  const metrics = [
    cpu != null && `CPU ${cpu}`,
    latest?.memory.usedBytes != null && `Mem ${formatBytes(latest.memory.usedBytes)}`,
    latest?.disk.availableBytes != null && `Disk ${formatBytes(latest.disk.availableBytes)} free`,
  ]
    .filter(Boolean)
    .join(" · ");
  const ariaParts = [occupancy, freeLabel, statusSummary, metrics].filter(Boolean).join(" · ");

  return (
    <Tooltip label={`Inspect ${workerLabel(worker)}`}>
      <button
        type="button"
        className="worker-lane-header"
        aria-label={`Inspect Worker ${workerLabel(worker)}`}
        aria-description={ariaParts}
        onClick={onSelect}
      >
        <span className="lane-identity">
          <span className="connection-dot" data-state={online ? "online" : "offline"} />
          <WorkerMark id={worker.workerId} label={workerLabel(worker)} osFamily={workerOsFamily(worker)} />
          <strong className="truncate" title={workerLabel(worker)}>
            {workerLabel(worker)}
          </strong>
          <span className="mono lane-worker-id" title={`Worker ID · ${worker.workerId}`}>
            {shortWorkerId(worker.workerId)}
          </span>
          <span className="visually-hidden">Inspect</span>
          <ArrowUpRight className="lane-inspect-icon" size={13} aria-hidden />
        </span>

        <span className="lane-capacity-group">
          <span className="lane-count tabular" data-full={schedulable && free === 0 ? "true" : undefined}>
            <span>{occupancy}</span>
            {freeLabel && (
              <>
                <span className="lane-sep" aria-hidden="true">·</span>
                <span className="lane-free-note">{freeLabel}</span>
              </>
            )}
          </span>
          {schedulable && slots != null && <SlotBar worker={worker} assignments={claims} />}
          {statuses.length > 0 && (
            <span className="lane-claims tabular" title={`Tasks in this view · ${statusSummary}`}>
              {statuses.map((item, idx) => (
                <span key={item.status} className="lane-claim-stat" data-status={item.status}>
                  {idx > 0 && <span className="lane-sep" aria-hidden="true">·</span>}
                  {item.label}
                </span>
              ))}
            </span>
          )}
          {schedulable && free !== null && free > 0 && backends.length > 0 && (
            <span className="lane-ready-harnesses" aria-label="Ready harnesses">
              {backends.map((kind) => (
                <span
                  className="worker-harness-pill-icon"
                  key={kind}
                  role="img"
                  title={`${harnessName(kind)} ready`}
                  aria-label={`${harnessName(kind)} ready`}
                >
                  <HarnessGlyph kind={kind} />
                </span>
              ))}
            </span>
          )}
        </span>

        <span className="lane-telemetry-group">
          <span className="lane-telemetry tabular" title={metrics || undefined}>
            {online && !metrics && (latest ? "No usage reported" : "No sample yet")}
            {cpu != null && <span><Cpu size={13} aria-hidden />{cpu}</span>}
            {latest?.memory.usedBytes != null && <span><MemoryStick size={13} aria-hidden />{formatBytes(latest.memory.usedBytes)}</span>}
            {latest?.disk.availableBytes != null && <span><HardDrive size={13} aria-hidden />{formatBytes(latest.disk.availableBytes)} free</span>}
          </span>
          {latest && worker.metrics.freshness === "stale" && <span className="lane-stale">Stale</span>}
          {latest && <span className="lane-scope">{metricScopeLabel(latest.scope)}</span>}
        </span>
      </button>
    </Tooltip>
  );
}
