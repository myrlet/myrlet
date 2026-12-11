/**
 * Worker Detail Drawer — right-side on-demand panel showing complete Worker details:
 * A. Header (identity, copyable ID, last contact, actions)
 * B. Capacity (running / max, Segmented Capacity Bar, available slots)
 * C. Active Executions (+ Claimable Queue when present)
 * D. Execution Backends & Models (grouped by Harness, honest about model reporting)
 * E. Capabilities & Roles
 * F. Enrollment & Access (secondary administrative metadata)
 */

import {
  ArrowUpRight,
  Copy,
  Ellipsis,
  PanelRightClose,
  Pencil,
  Shield,
  Terminal,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";

import type {
  PermissionTier,
  RotateWorkerResponse,
  SnapshotTaskSummary,
  WorkerDetail,
  WorkerRecord,
  WorkerUpdateRequest,
  WorkerUpdateResponse,
} from "../../api/types";
import { formatProgressCounts, formatRelativeTime, formatTimestamp } from "../../format";
import { shortId } from "../../model/shortId";
import { workerSlots } from "../../model/workerInventory";
import { workerLabel } from "../../model/workerPresence";
import { BrandMark } from "../BrandMark";
import { WorkerStatusBadge } from "../StatusBadge";
import { HarnessGlyph, harnessName } from "./WorkerInventory";
import { WorkerEditForm } from "./WorkerEditForm";
import { WorkerFacts } from "./WorkerFacts";
import { WorkerMetricsSection } from "./WorkerMetricsSection";
import type { FetchWorkerMetricsHistory } from "./useWorkerMetricsHistory";
import { useWorkerActions } from "./useWorkerActions";
import { useWorkerDetail } from "./useWorkerDetail";

function tierLabel(tier: PermissionTier): string {
  return tier === "owner" ? "Owner" : "Worker";
}

export interface WorkerDetailCanvasProps {
  readonly worker: WorkerRecord;
  /** Every loaded Snapshot Task summary; the drawer counts this Worker's claims. */
  readonly tasks: readonly SnapshotTaskSummary[];
  /** Dispatched claims loaded for this Worker. */
  readonly assignments: readonly SnapshotTaskSummary[];
  readonly canManage: boolean;
  readonly onApproveWorker: (workerId: string) => Promise<void>;
  readonly onRotateWorker: (workerId: string) => Promise<RotateWorkerResponse>;
  readonly onRevokeWorker: (workerId: string) => Promise<void>;
  readonly onUpdateWorker: (
    workerId: string,
    request: WorkerUpdateRequest,
  ) => Promise<WorkerUpdateResponse>;
  readonly onFetchWorkerDetail: (workerId: string) => Promise<WorkerDetail>;
  readonly onFetchWorkerMetricsHistory?: FetchWorkerMetricsHistory;
  readonly onSelectTask: (taskId: string) => void;
  readonly onFocusWorker?: (workerId: string) => void;
  readonly onOpenPairing: () => void;
  readonly onCopyText: (label: string, text: string) => void;
  readonly onCloseDrawer?: () => void;
}

export function WorkerDetailCanvas({
  worker,
  tasks,
  assignments,
  canManage,
  onApproveWorker,
  onRotateWorker,
  onRevokeWorker,
  onUpdateWorker,
  onFetchWorkerDetail,
  onFetchWorkerMetricsHistory,
  onSelectTask,
  onFocusWorker,
  onOpenPairing,
  onCopyText,
  onCloseDrawer,
}: WorkerDetailCanvasProps) {
  const {
    pending,
    busy,
    error,
    rotatedCredential,
    request,
    cancel,
    rotate,
    revoke,
    approve,
    update,
  } = useWorkerActions({
    workerId: worker.workerId,
    onApproveWorker,
    onRotateWorker,
    onRevokeWorker,
    onUpdateWorker,
  });
  const detail = useWorkerDetail(worker.workerId, onFetchWorkerDetail);
  const moreRef = useRef<HTMLDetailsElement>(null);
  const editWrapRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    void detail.loadOnce();
  }, [detail.loadOnce]);

  const [editing, setEditing] = useState(false);

  useEffect(() => {
    if (!editing) return;
    if (typeof editWrapRef.current?.scrollIntoView === "function") {
      editWrapRef.current.scrollIntoView({ block: "nearest", behavior: "smooth" });
    }
  }, [editing]);
  const [draftName, setDraftName] = useState(worker.name ?? "");
  const [draftRoles, setDraftRoles] = useState<string[]>(worker.roles);
  const [draftRole, setDraftRole] = useState("");
  const [draftTier, setDraftTier] = useState<PermissionTier>(worker.permissionTier);

  const capacity = workerSlots(worker);
  const online = worker.online && !worker.revoked;
  const busyCount = online ? Math.max(worker.activeTasks, assignments.length) : 0;
  const freeCount = Math.max(0, capacity - busyCount);
  const canApprove = canManage && !worker.revoked && worker.approval === "pending";
  const canEdit = canManage && !worker.revoked;
  const taskCount = tasks.filter((task) => task.claimedWorkerId === worker.workerId).length;

  const openEdit = (): void => {
    setDraftName(worker.name ?? "");
    setDraftRoles(worker.roles);
    setDraftRole("");
    setDraftTier(worker.permissionTier);
    cancel();
    setEditing((current) => !current);
  };

  const saveEdit = async (): Promise<void> => {
    const name = draftName.trim();
    const body: WorkerUpdateRequest = { roles: draftRoles };
    if (name !== "") {
      body.name = name;
    }
    if (draftTier !== worker.permissionTier) {
      body.permissionTier = draftTier;
    }
    if (await update(body)) {
      setEditing(false);
    }
  };

  return (
    <article className="worker-detail" aria-label={`${workerLabel(worker)} details`}>
      {/* A. Header */}
      <header className="worker-drawer-header">
        <div className="worker-drawer-header-top">
          <div className="worker-detail-title-row">
            <span className="worker-drawer-logo" aria-hidden="true">
              <BrandMark size={18} />
            </span>
            <h3 className="worker-detail-name">{workerLabel(worker)}</h3>
            <WorkerStatusBadge
              online={worker.online}
              revoked={worker.revoked}
              approval={worker.approval}
            />
            <span className="worker-tier-badge" data-tier={worker.permissionTier}>
              {worker.permissionTier === "owner" ? (
                <Shield size={11} strokeWidth={1.75} aria-hidden="true" />
              ) : (
                <Terminal size={11} strokeWidth={1.75} aria-hidden="true" />
              )}
              {tierLabel(worker.permissionTier)}
            </span>
          </div>
          {onCloseDrawer ? (
            <button
              type="button"
              className="icon-button"
              aria-label="Close Worker detail"
              title="Close Worker detail"
              onClick={onCloseDrawer}
            >
              <PanelRightClose size={15} strokeWidth={1.75} aria-hidden="true" />
            </button>
          ) : null}
        </div>

        <div className="worker-detail-subline">
          <button
            type="button"
            className="worker-id-chip mono"
            aria-label={`Copy Worker ID ${worker.workerId}`}
            title={`Copy Worker ID ${worker.workerId}`}
            onClick={() => onCopyText("Worker ID", worker.workerId)}
          >
            <span>{worker.workerId}</span>
            <Copy size={11} strokeWidth={1.75} aria-hidden="true" />
          </button>
          <span className="worker-detail-contact">
            Last contact{" "}
            <span
              className="tabular"
              title={
                worker.lastSeenAtMs == null
                  ? "No Hub contact recorded"
                  : formatTimestamp(worker.lastSeenAtMs)
              }
            >
              {worker.lastSeenAtMs == null ? "Unknown" : formatRelativeTime(worker.lastSeenAtMs)}
            </span>
          </span>
        </div>

        <div className="worker-detail-actions">
          {canApprove ? (
            <button
              type="button"
              className="button button-sm button-primary"
              aria-label={`Approve ${worker.workerId}`}
              disabled={busy}
              onClick={() => void approve()}
            >
              Approve
            </button>
          ) : null}
          {worker.revoked ? (
            <button type="button" className="button button-sm" onClick={onOpenPairing}>
              Pair again
            </button>
          ) : (
            <>
              {onFocusWorker === undefined ? null : (
                <button
                  type="button"
                  className="button button-sm worker-view-tasks"
                  title="Show this Worker's Tasks in the workspace"
                  onClick={() => onFocusWorker(worker.workerId)}
                >
                  View tasks ({taskCount}) <ArrowUpRight size={13} strokeWidth={1.75} aria-hidden="true" />
                </button>
              )}
              {canEdit ? (
                <button
                  type="button"
                  className="button button-sm"
                  data-active={editing ? "true" : undefined}
                  aria-expanded={editing}
                  aria-controls="worker-edit-form"
                  disabled={busy}
                  onClick={openEdit}
                >
                  <Pencil size={12} strokeWidth={1.75} aria-hidden="true" />
                  <span>Edit</span>
                </button>
              ) : null}
              {canEdit ? (
                <details
                  className="worker-more"
                  ref={moreRef}
                  onBlur={(event) => {
                    if (!event.currentTarget.contains(event.relatedTarget)) {
                      event.currentTarget.open = false;
                    }
                  }}
                  onKeyDown={(event) => {
                    if (event.key === "Escape" && event.currentTarget.open) {
                      event.preventDefault();
                      event.stopPropagation();
                      event.currentTarget.open = false;
                      event.currentTarget.querySelector("summary")?.focus();
                    }
                  }}
                >
                  <summary aria-label="More actions" title="More actions">
                    <Ellipsis size={16} strokeWidth={1.75} />
                  </summary>
                  <div
                    className="worker-more-options"
                    onClick={() => {
                      if (moreRef.current) {
                        moreRef.current.open = false;
                        moreRef.current.querySelector("summary")?.focus();
                      }
                    }}
                  >
                    <button type="button" disabled={busy} onClick={() => request("rotate")}>
                      Rotate credential
                    </button>
                    <button
                      className="danger-option"
                      type="button"
                      disabled={busy}
                      onClick={() => request("revoke")}
                    >
                      Revoke
                    </button>
                  </div>
                </details>
              ) : null}
            </>
          )}
        </div>
      </header>

      <div className="worker-drawer-body">
        {error ? (
          <div className="alert alert-error" role="alert">
            <span>{error}</span>
          </div>
        ) : null}

        {editing && canEdit ? (
          <div ref={editWrapRef}>
            <WorkerEditForm
              workerId={worker.workerId}
              draftName={draftName}
              onDraftNameChange={setDraftName}
              draftRoles={draftRoles}
              onDraftRolesChange={setDraftRoles}
              draftRole={draftRole}
              onDraftRoleChange={setDraftRole}
              draftTier={draftTier}
              onDraftTierChange={setDraftTier}
              busy={busy}
              onSubmit={() => {
                void saveEdit();
              }}
              onCancel={() => setEditing(false)}
            />
          </div>
        ) : null}

        {canEdit && (pending === "rotate" || pending === "revoke") ? (
          <div className="worker-confirm" role="group" aria-label="Confirm credential action">
            <button type="button" className="button button-sm" disabled={busy} onClick={cancel}>
              Cancel
            </button>
            <button
              type="button"
              className={`button button-sm ${pending === "revoke" ? "button-danger" : "button-primary"}`}
              disabled={busy}
              onClick={() => void (pending === "rotate" ? rotate() : revoke())}
            >
              {pending === "revoke" ? "Confirm revoke" : "Confirm rotate"}
            </button>
          </div>
        ) : null}

        {pending === "revoke" ? (
          <div className="alert alert-error" role="alert">
            <span>
              Revoking disconnects this Worker immediately and its stored credential stops working.
              This cannot be undone; pair the host again to reconnect.
            </span>
          </div>
        ) : null}

        {rotatedCredential ? (
          <div className="progress-block">
            <span className="field-label">New credential (shown once)</span>
            <div className="copy-row">
              <code className="code-block">{rotatedCredential}</code>
              <button
                type="button"
                className="button button-sm"
                onClick={() => onCopyText("worker credential", rotatedCredential)}
              >
                Copy
              </button>
            </div>
            <span className="field-hint">
              Import it on the host with <span className="mono">myrlet import worker --file &lt;path&gt;</span>.
            </span>
          </div>
        ) : null}

        {worker.approval === "pending" ? (
          <div className="alert alert-info" role="status">
            <span>
              This Worker is connected and reporting, but the Hub schedules no work to it until an
              Admin approves it.
            </span>
          </div>
        ) : null}

        {/* B. Capacity */}
        <section className="worker-drawer-section" aria-label="Capacity">
          <header className="worker-section-head">
            <span className="worker-section-title">Capacity</span>
            <span className="worker-capacity-summary tabular">
              {capacity === 0
                ? "Not reported"
                : online
                  ? `${busyCount} / ${capacity} running · ${freeCount} free`
                  : `Last reported ${capacity}`}
            </span>
          </header>
          {worker.inventory === null ? (
            <p className="worker-section-empty">
              This Worker has not reported its runtime configuration yet.
            </p>
          ) : capacity === 0 ? (
            <p className="worker-section-empty">
              Reported capacity is 0; this Worker will not claim Tasks.
            </p>
          ) : capacity <= 12 ? (
            <div
              className="worker-capacity-segments"
              role="progressbar"
              aria-label="Worker capacity"
              aria-valuemin={0}
              aria-valuemax={capacity}
              aria-valuenow={online ? Math.min(capacity, busyCount) : 0}
              data-online={online ? "true" : "false"}
            >
              {Array.from({ length: capacity }, (_unused, index) => (
                <span
                  key={index}
                  className="worker-capacity-segment"
                  data-occupied={online && index < busyCount ? "true" : "false"}
                  aria-hidden="true"
                />
              ))}
            </div>
          ) : (
            <div
              className="worker-capacity-bar"
              role="progressbar"
              aria-label="Worker capacity"
              aria-valuemin={0}
              aria-valuemax={capacity}
              aria-valuenow={online ? Math.min(capacity, busyCount) : 0}
              data-online={online ? "true" : "false"}
            >
              <span
                className="worker-capacity-bar-fill"
                style={{
                  width: online ? `${Math.min(100, Math.round((busyCount / capacity) * 100))}%` : "0%",
                }}
              />
            </div>
          )}
        </section>

        {/* B2. Resources & Trend (#232) */}
        <WorkerMetricsSection
          worker={worker}
          online={online}
          onFetchMetricsHistory={onFetchWorkerMetricsHistory}
        />

        {/* C. Active Executions (+ Claimable Queue) */}
        <section className="worker-drawer-section" aria-label="Active executions">
          <header className="worker-section-head">
            <span className="worker-section-title">Active Executions</span>
            {assignments.length > 0 ? (
              <span className="worker-section-note tabular">{assignments.length}</span>
            ) : null}
          </header>
          {assignments.length === 0 ? (
            <p className="worker-section-empty">
              {online ? "No Tasks currently running." : "Worker is offline."}
            </p>
          ) : (
            <ul className="worker-slot-list worker-active-task-list">
              {assignments.map((task) => {
                const progress =
                  task.progressSummary !== null ? formatProgressCounts(task.progressSummary) : null;
                return (
                  <li key={task.id} className="worker-slot-row" data-slot={task.slotId ?? "unmapped"}>
                    <span className="worker-slot-body">
                      <button
                        type="button"
                        className="slot-task-title slot-task-link"
                        onClick={() => onSelectTask(task.id)}
                      >
                        {task.title}
                      </button>
                      <span className="slot-task-meta tabular">
                        {task.executorKind ? (
                          <span className="slot-harness-glyph" data-kind={task.executorKind} aria-hidden="true">
                            <HarnessGlyph kind={task.executorKind} />
                          </span>
                        ) : null}
                        {task.executorKind ? <span>{harnessName(task.executorKind)}</span> : null}
                        {progress !== null ? (
                          <>
                            <span aria-hidden="true">·</span>
                            <span>{progress} steps</span>
                          </>
                        ) : null}
                        {task.activityCount > 0 ? (
                          <>
                            <span aria-hidden="true">·</span>
                            <span>
                              {task.activityCount} {task.activityCount === 1 ? "event" : "events"}
                            </span>
                          </>
                        ) : null}
                        <span aria-hidden="true">·</span>
                        <span title={`Last updated ${formatTimestamp(task.updatedAtMs)}`}>
                          {formatRelativeTime(task.updatedAtMs)}
                        </span>
                      </span>
                    </span>
                    <ArrowUpRight size={13} className="worker-task-row-arrow" aria-hidden="true" />
                  </li>
                );
              })}
            </ul>
          )}
          {online && capacity > 0 && worker.activeTasks > assignments.length ? (
            <p className="worker-section-note">
              {`${worker.activeTasks - assignments.length} more running Tasks are outside the current Snapshot.`}
            </p>
          ) : null}

          {detail.status === "ready" && detail.detail !== null && detail.detail.claimableTaskIds.length > 0 ? (
            <div className="worker-claimable" aria-label="Claimable queue">
              <header className="worker-section-head">
                <span className="worker-section-title">Claimable Queue</span>
                <span className="worker-section-note tabular">
                  {detail.detail.claimableTaskIds.length} ready
                </span>
              </header>
              <ul className="worker-slot-list worker-active-task-list">
                {detail.detail.claimableTaskIds.slice(0, 6).map((taskId) => {
                  const matched = tasks.find((candidate) => candidate.id === taskId);
                  return (
                    <li key={taskId} className="worker-slot-row">
                      <span className="worker-slot-body">
                        <button
                          type="button"
                          className="slot-task-title slot-task-link"
                          onClick={() => onSelectTask(taskId)}
                        >
                          {matched?.title ?? shortId(taskId)}
                        </button>
                        <span className="slot-task-meta tabular">
                          <span className="mono">{shortId(taskId)}</span>
                          {matched ? (
                            <>
                              <span aria-hidden="true">·</span>
                              <span>Updated {formatRelativeTime(matched.updatedAtMs)}</span>
                            </>
                          ) : null}
                        </span>
                      </span>
                      <ArrowUpRight size={13} className="worker-task-row-arrow" aria-hidden="true" />
                    </li>
                  );
                })}
              </ul>
              {detail.detail.claimableTaskIds.length > 6 ? (
                <p className="worker-section-note">
                  +{detail.detail.claimableTaskIds.length - 6} more claimable Tasks
                </p>
              ) : null}
            </div>
          ) : null}
        </section>

        {/* D. Execution Backends & Models, E. Capabilities & Roles, F. Enrollment & Access */}
        <WorkerFacts
          worker={worker}
          detail={detail.detail}
          detailStatus={detail.status}
          detailError={detail.error}
          onRetryDetail={() => {
            void detail.retry();
          }}
        />
      </div>
    </article>
  );
}
