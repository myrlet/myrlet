import { WorkerMark } from "./WorkerMark";
import { Tooltip } from "../../shared/ui/Tooltip";
import { ArrowUpRight } from "lucide-react";
import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { formatCompactDateTime, formatTimestamp } from "../../format";
import { metricScopeLabel, workerUsage } from "../../model/workerMetrics";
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
  const offline = occupancy === "offline";
  const freeLabel = schedulable && free !== null
    ? slots === 0
      ? "0 slots"
      : free === 0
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
  const readings = latest ? workerUsage(latest) : [];
  const measured = readings.some(reading => reading.amount !== "—");
  const sampled = latest && formatCompactDateTime(latest.sampledAtMs, "second");
  const stale = latest && worker.metrics.freshness === "stale";
  const description = [occupancy, freeLabel, worker.draining && "Draining", statusSummary,
    latest && metricScopeLabel(latest.scope), stale && "Stale", sampled && `Sampled ${sampled}`,
    readings.map(r => `${r.label} ${r.percent == null ? r.amount : `${r.percent}% used · ${r.amount}`}`).join(" · "),
  ].filter(Boolean).join(" · ");

  return (
    <Tooltip label={`Inspect ${workerLabel(worker)}`}>
      <button
        type="button"
        className="worker-lane-header"
        aria-label={`Inspect Worker ${workerLabel(worker)}`}
        aria-description={description}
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
          {worker.draining && <span className="worker-draining-tag">Draining</span>}
          <span className="visually-hidden">Inspect</span>
          <ArrowUpRight className="lane-inspect-icon" size={13} aria-hidden />
        </span>

        <span className="lane-capacity-group">
          {(!offline || freeLabel) && <span className="lane-count tabular" data-full={schedulable && (slots ?? 0) > 0 && free === 0 ? "true" : undefined}>
            {!offline && <span>{occupancy}</span>}
            {!offline && freeLabel && <span className="lane-sep" aria-hidden="true">·</span>}
            {freeLabel && <span className="lane-free-note">{freeLabel}</span>}
          </span>}
          {schedulable && slots != null && <SlotBar worker={worker} assignments={claims} />}
          {statuses.length > 0 && (
            <span className="lane-claims tabular" title={`Tasks in this view · ${statusSummary}`}>
              {!online && <span>Last observed</span>}
              {statuses.map((item, idx) => (
                <span key={item.status} className="lane-claim-stat" data-status={item.status}>
                  {idx > 0 && <span className="lane-sep" aria-hidden="true">·</span>}
                  {item.label}
                </span>
              ))}
            </span>
          )}
          {schedulable && !worker.draining && free !== null && free > 0 && backends.length > 0 && (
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

        {online && <span className="lane-telemetry-group" data-stale={stale || undefined} data-alert={readings.some(r => r.level) || undefined}>
          {latest && <span className="lane-sample tabular">
            <span>{metricScopeLabel(latest.scope)}</span>
            {stale && <span className="lane-stale">Stale</span>}
            <time title={`Sampled ${formatTimestamp(latest.sampledAtMs)}`}>Sampled {sampled}</time>
          </span>}
          {measured ? <span className="lane-telemetry tabular">
            {readings.map(({ label, amount, percent, level }) => (
              <span key={label} className="lane-resource" data-level={level}>
                <span className="lane-metric-label">{label}</span>
                <strong>{percent == null ? amount : `${percent}%`}</strong>
                {percent != null && <>
                  <span className="lane-amount">{amount}</span>
                  <span className="lane-meter" aria-hidden><i style={{ width: `${percent}%` }} /></span>
                </>}
              </span>
            ))}
          </span> : <span>{latest ? "No usage reported" : "No sample yet"}</span>}
        </span>}
      </button>
    </Tooltip>
  );
}
