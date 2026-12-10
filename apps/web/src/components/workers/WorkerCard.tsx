/**
 * Full-width Worker Overview row — 4 aligned columns following the natural
 * static-to-dynamic reading flow:
 * 1. Worker (Identity: Myrlet logo + presence, name, status, short ID, last contact)
 * 2. Harnesses (Default Harness icon + name, plus secondary Harness brand icons)
 * 3. Concurrency (Running / Max, free count, neutral Segmented Capacity Bar)
 * 4. Active Tasks (Clickable running Tasks with Harness icon & progress, or Idle)
 */

import type { KeyboardEvent as ReactKeyboardEvent } from "react";
import { ArrowUpRight } from "lucide-react";

import type { SnapshotTaskSummary, WorkerRecord } from "../../api/types";
import { formatProgressCounts, formatRelativeTime } from "../../format";
import { workerExecutorKinds, workerSlots } from "../../model/workerInventory";
import { compactWorkerMetricsSummary } from "../../model/workerMetrics";
import { isWorkerOnline, workerLabel } from "../../model/workerPresence";
import { BrandMark } from "../BrandMark";
import { WorkerStatusBadge } from "../StatusBadge";
import { HarnessGlyph, harnessName } from "./WorkerInventory";
import { shortWorkerId, workerState } from "./workerFilters";
import type { WorkerFilter } from "./workerFilters";

export interface WorkerRowProps {
  readonly worker: WorkerRecord;
  /** Dispatched claims loaded into the bounded Snapshot read model. */
  readonly assignments: readonly SnapshotTaskSummary[];
  readonly selected: boolean;
  /** Roving tabindex: only the focused/selected option is tabbable. */
  readonly tabIndex: number;
  readonly onSelect: (workerId: string) => void;
  readonly onSelectTask?: (taskId: string) => void;
}

const PRESENCE_LABELS: Record<Exclude<WorkerFilter, "all">, string> = {
  approved: "Online",
  pending: "Awaiting approval",
  offline: "Offline",
  revoked: "Revoked",
};

function presenceLabel(worker: WorkerRecord): string {
  return PRESENCE_LABELS[workerState(worker)];
}

export function WorkerRow({
  worker,
  assignments,
  selected,
  tabIndex,
  onSelect,
  onSelectTask,
}: WorkerRowProps) {
  const kinds = workerExecutorKinds(worker);
  const online = isWorkerOnline(worker);
  const state = workerState(worker);
  const capacity = workerSlots(worker);
  const busy = online ? Math.max(worker.activeTasks, assignments.length) : 0;
  const free = Math.max(0, capacity - busy);
  const pct = online && capacity > 0 ? Math.min(100, Math.round((busy / capacity) * 100)) : 0;
  const compactMetrics = compactWorkerMetricsSummary(worker.metrics);

  const onRowKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>): void => {
    if (event.target !== event.currentTarget) return;
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      onSelect(worker.workerId);
    }
  };

  return (
    <li role="presentation" className="worker-overview-item">
      <div
        role="option"
        className="worker-overview-row"
        aria-selected={selected}
        aria-label={`${workerLabel(worker)} — ${presenceLabel(worker)}`}
        tabIndex={tabIndex}
        data-worker-id={worker.workerId}
        data-state={state}
        onClick={() => onSelect(worker.workerId)}
        onKeyDown={onRowKeyDown}
      >
        {/* 1. Worker Identity */}
        <div className="worker-col-identity">
          <span className="worker-row-badge" data-state={state} aria-hidden="true">
            <BrandMark size={19} className="worker-row-logo" />
          </span>
          <span className="worker-row-identity">
            <span className="worker-row-title-line">
              <span className="worker-row-name">{workerLabel(worker)}</span>
              <WorkerStatusBadge
                online={worker.online}
                revoked={worker.revoked}
                approval={worker.approval}
              />
            </span>
            <span className="worker-row-meta tabular">
              <span className="mono">{shortWorkerId(worker.workerId)}</span>
              <span aria-hidden="true">·</span>
              <span
                title={
                  worker.lastSeenAtMs == null
                    ? "Last Hub contact unknown"
                    : `Last Hub contact ${new Date(worker.lastSeenAtMs).toISOString()}`
                }
              >
                {worker.lastSeenAtMs == null ? "Unknown" : formatRelativeTime(worker.lastSeenAtMs)}
              </span>
              {worker.unknownCapabilities.length > 0 ? (
                <>
                  <span aria-hidden="true">·</span>
                  <span
                    className="worker-row-warning"
                    title={`Unregistered capabilities: ${worker.unknownCapabilities.join(", ")}`}
                  >
                    {worker.unknownCapabilities.length} unknown
                  </span>
                </>
              ) : null}
            </span>
          </span>
        </div>

        {/* 2. Harnesses */}
        <div className="worker-col-harnesses">
          {kinds.length === 0 ? (
            <span className="worker-exec-idle">—</span>
          ) : (
            <span
              className="worker-row-harnesses"
              aria-label={`Harnesses: ${kinds.map(harnessName).join(", ")}`}
            >
              {kinds.map((kind, index) => {
                const isDefault = index === 0;
                const isProcess = kind === "process";
                return (
                  <span
                    key={kind}
                    role="img"
                    aria-label={isDefault ? `${harnessName(kind)} (default)` : harnessName(kind)}
                    className="worker-harness-chip-icon"
                    data-kind={kind}
                    data-default={isDefault ? "true" : undefined}
                    data-process={isProcess ? "true" : undefined}
                    title={isDefault ? `${harnessName(kind)} (default)` : harnessName(kind)}
                  >
                    <HarnessGlyph kind={kind} />
                  </span>
                );
              })}
            </span>
          )}
        </div>

        {/* 3. Concurrency */}
        <div className="worker-col-concurrency">
          <span className="worker-concurrency-head tabular">
            <span className="worker-concurrency-ratio">
              {capacity === 0 ? "—" : online ? `${busy} / ${capacity}` : `${capacity}`}
            </span>
            <span className="worker-concurrency-sub">
              {capacity === 0
                ? "Not reported"
                : !online
                  ? "Last reported"
                  : free === 0
                    ? "0 free"
                    : `${free} free`}
            </span>
          </span>
          {capacity === 0 ? (
            <span className="worker-capacity-bar" data-online="false" aria-hidden="true" />
          ) : capacity <= 12 ? (
            <span
              className="worker-capacity-segments worker-capacity-segments-row"
              data-online={online ? "true" : "false"}
              aria-hidden="true"
            >
              {Array.from({ length: capacity }, (_unused, index) => (
                <span
                  key={index}
                  className="worker-capacity-segment"
                  data-occupied={online && index < busy ? "true" : "false"}
                />
              ))}
            </span>
          ) : (
            <span
              className="worker-capacity-bar worker-capacity-bar-row"
              data-online={online ? "true" : "false"}
              aria-hidden="true"
            >
              <span className="worker-capacity-bar-fill" style={{ width: `${pct}%` }} />
            </span>
          )}
          {compactMetrics.hasAny ? (
            <span
              className="worker-row-metrics mono"
              data-stale={compactMetrics.stale ? "true" : undefined}
              title={
                worker.metrics.latest
                  ? `Sampled ${new Date(worker.metrics.latest.sampledAtMs).toLocaleString()}`
                  : undefined
              }
            >
              {compactMetrics.cpuText ? <span>CPU {compactMetrics.cpuText}</span> : null}
              {compactMetrics.memText ? <span>Mem {compactMetrics.memText}</span> : null}
              {compactMetrics.diskFreeText ? <span>Disk {compactMetrics.diskFreeText}</span> : null}
              {compactMetrics.stale ? (
                <span className="worker-row-metrics-stale">Stale</span>
              ) : null}
            </span>
          ) : null}
        </div>

        {/* 4. Active Tasks */}
        <div className="worker-col-tasks">
          {assignments.length === 0 ? (
            <span className="worker-exec-idle">
              {online
                ? worker.activeTasks > 0
                  ? `${worker.activeTasks} running (outside Snapshot)`
                  : "Idle"
                : "—"}
            </span>
          ) : (
            <div className="worker-exec-tasks">
              {assignments.map((task) => {
                const summary = task.progressSummary;
                const progress = summary !== null ? formatProgressCounts(summary) : null;
                const progressPct =
                  summary !== null && summary.totalSteps > 0
                    ? Math.min(100, Math.round((summary.resolvedSteps / summary.totalSteps) * 100))
                    : 0;
                return (
                  <button
                    key={task.id}
                    type="button"
                    className="worker-exec-task-btn"
                    title={`Open Task: ${task.title}`}
                    onClick={(event) => {
                      event.stopPropagation();
                      onSelectTask?.(task.id);
                    }}
                  >
                    {task.executorKind ? (
                      <span
                        className="worker-harness-pill-icon"
                        data-kind={task.executorKind}
                        aria-hidden="true"
                      >
                        <HarnessGlyph kind={task.executorKind} />
                      </span>
                    ) : null}
                    <span className="worker-exec-task-title">{task.title}</span>
                    {progress !== null ? (
                      <span
                        className="worker-exec-task-progress-group tabular"
                        title={`Progress: ${progress} steps`}
                      >
                        <span className="worker-exec-progress-rail" aria-hidden="true">
                          <span
                            className="worker-exec-progress-fill"
                            style={{ width: `${progressPct}%` }}
                          />
                        </span>
                        <span className="worker-exec-task-progress">{progress}</span>
                      </span>
                    ) : task.activityCount > 0 ? (
                      <span className="worker-exec-task-progress tabular">
                        {task.activityCount} {task.activityCount === 1 ? "event" : "events"}
                      </span>
                    ) : null}
                    <ArrowUpRight size={11} className="worker-exec-task-arrow" aria-hidden="true" />
                  </button>
                );
              })}
              {online && worker.activeTasks > assignments.length ? (
                <span className="worker-exec-more tabular">
                  +{worker.activeTasks - assignments.length} outside Snapshot
                </span>
              ) : null}
            </div>
          )}
        </div>
      </div>
    </li>
  );
}
