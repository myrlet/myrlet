/**
 * Workspace Inspector: the right-hand panel shown when no Task is selected.
 *
 * It is a lean attention + Worker rail only — queued/dispatched Tasks that can
 * be opened, Registered/Online/Offline Worker counts plus reported Slot totals,
 * and a Manage shortcut into the Workers view. Snapshot totals live in the
 * status bar, so they are not repeated here. No render claims a success
 * verdict, health score, or progress percentage.
 */

import { shortId } from "../model/shortId";
import { workerExecutorKinds, workerSlots } from "../model/workerInventory";
import { isWorkerOnline, workerLabel } from "../model/workerPresence";
import { ArrowUpRight, Server, X } from "lucide-react";

import type { SnapshotTaskSummary, WorkerRecord } from "../api/types";
import { formatCount, formatRelativeTime } from "../format";
import type { TaskStatus } from "../api/types";
import { TaskStatusBadge } from "./StatusBadge";

export interface WorkspaceInspectorProps {
  tasks: readonly SnapshotTaskSummary[];
  workers: readonly WorkerRecord[];
  onSelectTask: (taskId: string) => void;
  onOpenWorkers: () => void;
  onClose: () => void;
}

const ATTENTION_STATUSES: readonly TaskStatus[] = ["dispatched", "queued"];

function workerInventoryLabel(worker: WorkerRecord): string {
  const slots = workerSlots(worker);
  const executorKinds = workerExecutorKinds(worker);
  if (slots === 0) {
    return "No Slots reported";
  }
  const kinds = executorKinds.length === 0 ? "no executors" : executorKinds.join(", ");
  return `${slots} ${slots === 1 ? "Slot" : "Slots"} · ${kinds}`;
}

function workerStateLabel(worker: WorkerRecord): string {
  if (worker.revoked) {
    return "revoked";
  }
  if (worker.approval === "pending") {
    return "awaiting approval";
  }
  return worker.online ? "online" : "offline";
}

interface StatCellProps {
  label: string;
  value: string;
  hint?: string;
}

function StatCell({ label, value, hint }: StatCellProps) {
  return (
    <div className="stat-cell" title={hint ?? `${label}: ${value}`}>
      <span className="stat-cell-value tabular">{value}</span>
      <span className="stat-cell-label">{label}</span>
    </div>
  );
}

export function WorkspaceInspector(props: WorkspaceInspectorProps) {
  const { tasks, workers, onSelectTask, onOpenWorkers, onClose } = props;

  const attentionTasks = tasks.filter((task) => ATTENTION_STATUSES.includes(task.status));

  const registeredCount = workers.length;
  const onlineCount = workers.filter((worker) => isWorkerOnline(worker)).length;
  const offlineCount = registeredCount - onlineCount;
  const slotTotal = workers.reduce((total, worker) => total + workerSlots(worker), 0);

  return (
    <aside
      className="inspector-pane"
      aria-label="Workspace inspector"
      style={{ display: "flex", flexDirection: "column", minHeight: 0, height: "100%" }}
    >
      <header className="inspector-header">
        <h2 className="inspector-title">Workspace Inspector</h2>
        <span className="header-spacer" />
        <button
          type="button"
          className="icon-button"
          onClick={onClose}
          aria-label="Close workspace inspector"
          title="Close workspace inspector"
        >
          <X size={15} aria-hidden="true" />
        </button>
      </header>

      <div className="inspector-body" style={{ flex: "1 1 auto", minHeight: 0, overflow: "auto" }}>
        <section className="inspector-section" aria-label="Queued and dispatched Tasks">
          <h3 className="inspector-section-title">Queued &amp; Dispatched</h3>
          {attentionTasks.length === 0 ? (
            <p className="detail-empty">No queued or dispatched tasks.</p>
          ) : (
            <ul className="attention-list">
              {attentionTasks.map((task) => (
                <li key={task.id}>
                  <button
                    type="button"
                    className="attention-row"
                    onClick={() => onSelectTask(task.id)}
                    title={`Open Task ${task.id}`}
                    aria-label={`Open Task ${task.title || task.id}`}
                  >
                    <TaskStatusBadge status={task.status} compact />
                    <span className="attention-body">
                      <span className="attention-title truncate">{task.title || task.id}</span>
                      <span className="attention-meta">
                        <span className="mono" title={task.id}>
                          {shortId(task.id)}
                        </span>
                        <span className="muted">
                          {" · "}
                          {formatRelativeTime(task.updatedAtMs)}
                        </span>
                      </span>
                    </span>
                    <ArrowUpRight size={13} aria-hidden="true" />
                  </button>
                </li>
              ))}
            </ul>
          )}
        </section>

        <section className="inspector-section" aria-label="Workers">
          <div className="inspector-section-head">
            <h3 className="inspector-section-title">Workers</h3>
            <button
              type="button"
              className="button button-sm button-ghost"
              onClick={onOpenWorkers}
              aria-label="Manage Workers"
              title="Manage Workers"
            >
              <Server size={12} aria-hidden="true" />
              <span>Manage</span>
            </button>
          </div>

          <div
            className="stat-grid meta-grid-2x2"
            style={{
              display: "grid",
              gridTemplateColumns: "repeat(4, minmax(0, 1fr))",
              gap: "1px",
            }}
          >
            <StatCell
              label="Registered"
              value={formatCount(registeredCount)}
              hint={`${registeredCount} Workers registered with this Hub`}
            />
            <StatCell
              label="Online"
              value={formatCount(onlineCount)}
              hint={`${onlineCount} Workers connected, approved, and not revoked`}
            />
            <StatCell
              label="Offline"
              value={formatCount(offlineCount)}
              hint={`${offlineCount} Workers not currently connected`}
            />
            <StatCell
              label="Slots"
              value={formatCount(slotTotal)}
              hint={`${slotTotal} Slots reported across all Workers`}
            />
          </div>

          {workers.length === 0 ? (
            <p className="detail-empty">No Workers registered yet.</p>
          ) : (
            <ul className="inspector-worker-list">
              {workers.map((worker) => {
                const online = isWorkerOnline(worker);
                return (
                  <li key={worker.workerId}>
                    <button
                      type="button"
                      className="inspector-worker"
                      onClick={onOpenWorkers}
                      title={`Open Workers — ${worker.workerId}`}
                      aria-label={`Worker ${workerLabel(worker)}, ${workerStateLabel(worker)}, ${workerSlots(worker)} Slots`}
                    >
                      <span
                        className="connection-dot"
                        data-state={online ? "online" : "offline"}
                        aria-hidden="true"
                      />
                      <span className="inspector-worker-body">
                        <span className="inspector-worker-id mono truncate">
                          {workerLabel(worker)}
                        </span>
                        <span className="inspector-worker-meta truncate">
                          {workerInventoryLabel(worker)}
                        </span>
                      </span>
                      <span
                        className="inspector-worker-count tabular"
                        title="Reported Slots"
                      >
                        {formatCount(workerSlots(worker))}
                      </span>
                    </button>
                  </li>
                );
              })}
            </ul>
          )}
        </section>
      </div>
    </aside>
  );
}
