/**
 * The right-hand detail canvas of the Workers master–detail overlay.
 *
 * One Worker at a time, with no nested accordions: the hero carries identity and
 * the credential actions, an in-place attribute editor sits directly under it,
 * the reported Slots are listed as real rows, and the capability/runtime facts
 * close the canvas. Every value is a Hub fact; detail-only timestamps state
 * loading or unavailable explicitly rather than inventing a time.
 */

import {
  ArrowUpRight,
  Copy,
  Ellipsis,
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
import { workerSlots } from "../../model/workerInventory";
import { workerLabel } from "../../model/workerPresence";
import { WorkerStatusBadge } from "../StatusBadge";
import { HarnessGlyph, harnessName } from "./WorkerInventory";
import { WorkerEditForm } from "./WorkerEditForm";
import { WorkerFacts } from "./WorkerFacts";
import { useWorkerActions } from "./useWorkerActions";
import { useWorkerDetail } from "./useWorkerDetail";

function tierLabel(tier: PermissionTier): string {
  return tier === "owner" ? "Owner" : "Worker";
}

export interface WorkerDetailCanvasProps {
  readonly worker: WorkerRecord;
  /** Every loaded Snapshot Task summary; the canvas counts this Worker's claims. */
  readonly tasks: readonly SnapshotTaskSummary[];
  /** Dispatched claims loaded for this Worker, used to map Slot rows. */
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
  readonly onSelectTask: (taskId: string) => void;
  readonly onFocusWorker?: (workerId: string) => void;
  readonly onOpenPairing: () => void;
  readonly onCopyText: (label: string, text: string) => void;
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
  onSelectTask,
  onFocusWorker,
  onOpenPairing,
  onCopyText,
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

  useEffect(() => {
    void detail.loadOnce();
  }, [detail.loadOnce]);

  const [editing, setEditing] = useState(false);
  const [draftName, setDraftName] = useState(worker.name ?? "");
  const [draftRoles, setDraftRoles] = useState<string[]>(worker.roles);
  const [draftRole, setDraftRole] = useState("");
  const [draftTier, setDraftTier] = useState<PermissionTier>(worker.permissionTier);

  const capacity = workerSlots(worker);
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
      <header className="worker-detail-hero">
        <div className="worker-detail-heading">
          <div className="worker-detail-title-row">
            <h3 className="worker-detail-name">{workerLabel(worker)}</h3>
            <WorkerStatusBadge
              online={worker.online}
              revoked={worker.revoked}
              approval={worker.approval}
            />
            <span className="worker-tier-badge" data-tier={worker.permissionTier}>
              {worker.permissionTier === "owner" ? (
                <Shield size={12} strokeWidth={1.75} aria-hidden="true" />
              ) : (
                <Terminal size={12} strokeWidth={1.75} aria-hidden="true" />
              )}
              {tierLabel(worker.permissionTier)}
            </span>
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
              <Copy size={12} strokeWidth={1.75} aria-hidden="true" />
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

      {error ? (
        <div className="alert alert-error" role="alert">
          <span>{error}</span>
        </div>
      ) : null}

      {editing && canEdit ? (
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
            Import it on the host with <span className="mono">worker credential-import</span>.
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

      <section className="worker-slots" aria-label="并发容量">
        <header className="worker-section-head">
          <span className="worker-section-title">
            并发容量
          </span>
          <span className="worker-capacity-summary tabular">
            {capacity === 0
              ? "未报告"
              : worker.online && !worker.revoked
                ? `运行中 ${worker.activeTasks} / ${capacity} · 剩余 ${Math.max(0, capacity - worker.activeTasks)}`
                : `上次报告容量 ${capacity}`}
          </span>
          {worker.revoked ? (
            <span className="worker-section-note">已吊销</span>
          ) : worker.inventory === null ? (
            <span className="worker-section-note">未上报</span>
          ) : !worker.online ? (
            <span className="worker-section-note">离线</span>
          ) : null}
        </header>
        {worker.inventory === null ? (
          <p className="worker-section-empty">
            该 Worker 尚未上报运行配置，并发容量未知。
          </p>
        ) : capacity === 0 ? (
          <p className="worker-section-empty">该 Worker 上报并发容量为 0，不会认领任务。</p>
        ) : (
          <>
            <div
              className="worker-capacity-bar"
              role="progressbar"
              aria-label="Worker 并发容量"
              aria-valuemin={0}
              aria-valuemax={capacity}
              aria-valuenow={worker.online ? Math.min(capacity, worker.activeTasks) : 0}
              data-online={worker.online && !worker.revoked ? "true" : "false"}
              data-full={worker.online && worker.activeTasks >= capacity ? "true" : undefined}
            >
              <span
                className="worker-capacity-bar-fill"
                style={{
                  width:
                    worker.online && !worker.revoked
                      ? `${Math.min(100, Math.round((worker.activeTasks / capacity) * 100))}%`
                      : "0%",
                }}
              />
            </div>
            {assignments.length === 0 ? (
              <p className="worker-section-empty">
                {worker.online && !worker.revoked
                  ? `当前空闲，可并行 ${capacity} 个任务。`
                  : "当前无运行中任务。"}
              </p>
            ) : (
              <ul className="worker-slot-list worker-active-task-list">
                {assignments.map((task) => {
                  const progress = formatProgressCounts(task.progressSummary);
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
                        <span className="slot-task-meta">
                          {task.executorKind ? (
                            <span className="slot-harness-glyph" data-kind={task.executorKind} aria-hidden="true">
                              <HarnessGlyph kind={task.executorKind} />
                            </span>
                          ) : null}
                          {task.executorKind ? <span>{harnessName(task.executorKind)}</span> : null}
                          <span
                            className="slot-task-note tabular"
                            title={
                              task.progressSummary === null
                                ? "尚未报告执行进度"
                                : `Harness 上报进度：已完成 ${progress} 步`
                            }
                          >
                            {progress}
                          </span>
                        </span>
                      </span>
                    </li>
                  );
                })}
              </ul>
            )}
          </>
        )}
        {worker.online && capacity > 0 && worker.activeTasks > assignments.length ? (
          <p className="worker-section-note">
            {`另有 ${worker.activeTasks - assignments.length} 个运行中任务未在当前 Snapshot 中加载。`}
          </p>
        ) : null}
      </section>

      <WorkerFacts
        worker={worker}
        detail={detail.detail}
        detailStatus={detail.status}
        detailError={detail.error}
        onRetryDetail={() => {
          void detail.retry();
        }}
      />
    </article>
  );
}
