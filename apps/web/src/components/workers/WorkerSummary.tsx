import { Button } from "../../shared/ui/Button";
import { SpaceAccess, type SpaceAccessProps } from "./SpaceAccess";
import { WorkerClaims } from "./WorkerClaims";
import { WorkerMark } from "./WorkerMark";
import { MenuItem } from "../../shared/ui/DropdownMenu";
import { ArrowUpRight, Copy, Check, Braces, Pencil, Shield, Terminal } from "lucide-react";
import { useEffect, useState } from "react";
import { useCopyFeedback } from "../../shared/hooks/useCopyFeedback";

import type {
  PermissionTier,
  RotateWorkerResponse,
  SnapshotTaskSummary,
  WorkerDetail,
  WorkerRecord,
  WorkerUpdateRequest,
  WorkerUpdateResponse,
} from "../../api/types";
import { formatRelativeTime, formatTimestamp } from "../../format";
import { workerOsFamily, workerSlots } from "../../model/workerInventory";
import { workerLabel, isWorkerOnline } from "../../model/workerPresence";
import { SlotBar } from "./SlotBar";
import { JsonViewer } from "../../shared/ui/JsonViewer";
import { DetailActionMenu } from "../../shared/ui/DetailActionMenu";
import { WorkerDialog } from "./WorkerDialog";
import { WorkerStatusBadge } from "../StatusBadge";
import { WorkerEditForm } from "./WorkerEditForm";
import { Enrollment, WorkerFacts } from "./WorkerFacts";
import { WorkerMetricsSection } from "./WorkerMetricsSection";
import { useWorkerActions } from "./useWorkerActions";
import { useWorkerDetail } from "./useWorkerDetail";

export interface WorkerDetailCanvasProps {
  readonly access?: SpaceAccessProps;
  readonly worker: WorkerRecord;
  /** Every loaded Snapshot Task summary; the drawer counts this Worker's claims. */
  readonly tasks: readonly SnapshotTaskSummary[];
  /** Unreleased claims loaded for this Worker. */
  readonly assignments: readonly SnapshotTaskSummary[];
  readonly canManage: boolean;
  readonly onApproveWorker: (workerId: string) => Promise<void>;
  readonly onRotateWorker: (workerId: string) => Promise<RotateWorkerResponse>;
  readonly onRevokeWorker: (workerId: string) => Promise<void>;
  readonly onUpdateWorker: (workerId: string, request: WorkerUpdateRequest) => Promise<WorkerUpdateResponse>;
  readonly onFetchWorkerDetail: (workerId: string) => Promise<WorkerDetail>;
  /** Changes when the live stream (re)opens, on manual refresh and on visibility recovery. */
  readonly refreshRevision?: number;
  /** Changes when a Worker change hint arrives. */
  readonly workerRevision?: number;
  readonly onSelectTask: (taskId: string) => void;
  readonly onFocusWorker?: (workerId: string) => void;
  readonly onOpenPairing: () => void;
  readonly onCopyText: (label: string, text: string) => void;
}

export function WorkerDetailCanvas({
  access,
  worker,
  tasks,
  assignments,
  canManage,
  onApproveWorker,
  onRotateWorker,
  onRevokeWorker,
  onUpdateWorker,
  onFetchWorkerDetail,
  refreshRevision = 0,
  workerRevision = 0,
  onSelectTask,
  onFocusWorker,
  onOpenPairing,
  onCopyText,
}: WorkerDetailCanvasProps) {
  const { pending, busy, error, rotatedCredential, request, cancel, rotate, revoke, approve, update } =
    useWorkerActions({
      workerId: worker.workerId,
      onApproveWorker,
      onRotateWorker,
      onRevokeWorker,
      onUpdateWorker,
    });
  const detail = useWorkerDetail(worker.workerId, onFetchWorkerDetail, `${refreshRevision}/${workerRevision}`);
  const [activeTool, setActiveTool] = useState<"json" | "edit" | null>(null);
  const json = activeTool === "json";
  const editing = activeTool === "edit";
  const { copied, flash: flashCopied } = useCopyFeedback();
  useEffect(() => {
    if (canManage) void detail.loadOnce();
  }, [canManage, detail.loadOnce]);
  const [draftName, setDraftName] = useState(worker.name ?? "");
  const [draftTier, setDraftTier] = useState<PermissionTier>(worker.permissionTier);

  const capacity = workerSlots(worker);
  const online = isWorkerOnline(worker);
  const busyCount = worker.activeTasks;
  const freeCount = Math.max(0, capacity - busyCount);
  const canEdit = canManage && !worker.revoked;
  const canApprove = canEdit && worker.approval === "pending";
  const taskCount = tasks.filter((task) => task.claimedWorkerId === worker.workerId).length;
  const editDirty = draftName.trim() !== (worker.name ?? "").trim() || draftTier !== worker.permissionTier;

  const openEdit = (): void => {
    setDraftName(worker.name ?? "");
    setDraftTier(worker.permissionTier);
    cancel();
    setActiveTool((current) => (current === "edit" ? null : "edit"));
  };

  const openJson = (): void => {
    cancel();
    setActiveTool((current) => (current === "json" ? null : "json"));
  };

  const requestAction = (action: "rotate" | "revoke"): void => {
    setActiveTool(null);
    request(action);
  };

  const saveEdit = async (): Promise<void> => {
    if (!editDirty) return;
    const name = draftName.trim();
    const body: WorkerUpdateRequest = {};
    if (name !== "") {
      body.name = name;
    }
    if (draftTier !== worker.permissionTier) {
      body.permissionTier = draftTier;
    }
    if (await update(body)) {
      setActiveTool(null);
    }
  };

  return (
    <article className="worker-detail" aria-label={`${workerLabel(worker)} details`}>
      <header className="fleet-identity">
        <div>
          <div className="fleet-name">
            <WorkerMark id={worker.workerId} label={workerLabel(worker)} osFamily={workerOsFamily(worker)} />
            <h2>{workerLabel(worker)}</h2>
            <WorkerStatusBadge online={worker.online} revoked={worker.revoked} approval={worker.approval} />
            {worker.draining && <span className="worker-draining-tag">Draining</span>}
            <span className="lane-scope">
              {worker.permissionTier === "owner" ? <><Shield size={12} /> Owner</> : <><Terminal size={12} /> Worker</>}
            </span>
          </div>
          <div className="fleet-contact">
            <button
              className="bench-id mono"
              aria-label={`Copy Worker ID ${worker.workerId}`}
              onClick={async () => {
                try {
                  await navigator.clipboard.writeText(worker.workerId);
                } catch {
                  onCopyText("Worker ID", worker.workerId);
                  return;
                }
                flashCopied();
              }}
            >
              {worker.workerId}
              {copied ? <Check size={12} /> : <Copy size={12} />}
            </button>
            {!online && <span title={worker.lastSeenAtMs == null ? undefined : formatTimestamp(worker.lastSeenAtMs)}>
              Last contact {worker.lastSeenAtMs == null ? "unknown" : formatRelativeTime(worker.lastSeenAtMs)}
            </span>}
          </div>
          <Enrollment
            worker={worker}
            detail={detail.detail}
            detailStatus={detail.status}
            detailError={detail.error}
            onRetryDetail={() => {
              void detail.retry();
            }}
          />
        </div>
        <div className="worker-detail-actions">
          {canApprove ? (
            <Button
              size="sm" variant="primary"
              aria-label={`Approve ${worker.workerId}`}
              disabled={busy}
              onClick={() => void approve()}
            >
              Approve
            </Button>
          ) : null}
          {worker.revoked && canManage && (
            <Button size="sm" onClick={onOpenPairing}>
              Pair again
            </Button>
          )}
          {onFocusWorker === undefined ? null : (
            <Button
              size="sm" variant="primary" className="worker-view-tasks"
              title="Show this Worker's Tasks in the workspace"
              onClick={() => onFocusWorker(worker.workerId)}
            >
              View tasks ({taskCount}) <ArrowUpRight size={13} strokeWidth={1.75} aria-hidden="true" />
            </Button>
          )}
          {canEdit ? (
            <Button
              size="sm" className="worker-edit-action"
              aria-label="Edit"
              title="Edit worker"
              data-active={editing ? "true" : undefined}
              aria-expanded={editing}
              aria-controls={editing ? "worker-edit-form" : undefined}
              disabled={busy}
              onClick={openEdit}
            >
              <Pencil size={12} strokeWidth={1.75} aria-hidden="true" />
              <span>Edit</span>
            </Button>
          ) : null}
          <Button size="sm" aria-expanded={json} onClick={openJson}>
            <Braces size={13} />
            JSON
          </Button>
          {canEdit && (
            <DetailActionMenu label="More actions">
              <MenuItem className="activity-overflow-item" disabled={busy} onClick={() => requestAction("rotate")}>
                Rotate credential
              </MenuItem>
              <MenuItem
                className="activity-overflow-item danger-option"
                disabled={busy}
                onClick={() => requestAction("revoke")}
              >
                Revoke
              </MenuItem>
            </DetailActionMenu>
          )}
        </div>
      </header>
      {json && (
        <WorkerDialog title="Worker JSON" close={() => setActiveTool(null)}>
          <JsonViewer label="Worker JSON" value={detail.detail ?? worker} onCopyText={onCopyText} />
        </WorkerDialog>
      )}
      {error && !editing ? (
        <div className="alert alert-error" role="alert">
          <span>{error}</span>
        </div>
      ) : null}

      {editing && canEdit ? (
        <WorkerDialog title="Edit worker" close={() => setActiveTool(null)}>
          {error && <p role="alert">{error}</p>}
          <WorkerEditForm
            workerId={worker.workerId}
            draftName={draftName}
            onDraftNameChange={setDraftName}
            draftTier={draftTier}
            onDraftTierChange={setDraftTier}
            dirty={editDirty}
            busy={busy}
            onSubmit={() => {
              void saveEdit();
            }}
            onCancel={() => setActiveTool(null)}
          />
        </WorkerDialog>
      ) : null}

      {canEdit && (pending === "rotate" || pending === "revoke") ? (
        <div className="worker-confirm" role="group" aria-label="Confirm credential action">
          <Button size="sm" disabled={busy} onClick={cancel}>
            Cancel
          </Button>
          <Button size="sm" variant={pending === "revoke" ? "danger" : "primary"}
            disabled={busy}
            onClick={() => void (pending === "rotate" ? rotate() : revoke())}
          >
            {pending === "revoke" ? "Confirm revoke" : "Confirm rotate"}
          </Button>
        </div>
      ) : null}

      {pending === "rotate" && (
        <p className="muted">Rotation disconnects this worker and invalidates its current credential.</p>
      )}
      {pending === "revoke" ? (
        <div className="alert alert-error" role="alert">
          <span>
            Revoking disconnects this Worker immediately and its stored credential stops working. This cannot be undone;
            pair the host again to reconnect.
          </span>
        </div>
      ) : null}

      {rotatedCredential ? (
        <div className="progress-block">
          <span className="field-label">New credential (shown once)</span>
          <div className="copy-row">
            <code className="code-block">{rotatedCredential}</code>
            <Button
              size="sm"
              onClick={() => onCopyText("worker credential", rotatedCredential)}
            >
              Copy
            </Button>
          </div>
        </div>
      ) : null}

      {worker.approval === "pending" ? (
        <div className="alert alert-info" role="status">
          <span>The Hub schedules work on this worker after an administrator approves it.</span>
        </div>
      ) : null}

      <section className="fleet-strip" aria-label="Capacity">
        <strong>Capacity</strong>
        {!worker.inventory
          ? "Not reported"
          : online
            ? `${busyCount} / ${capacity} occupied · ${freeCount} free`
            : `${capacity} slots last reported`}
        <SlotBar worker={worker} assignments={assignments} onSelectTask={onSelectTask} />
      </section>
      <WorkerMetricsSection worker={worker} online={online} />

      <div className="fleet-lower">
        <WorkerClaims
          assignments={assignments}
          tasks={tasks}
          busy={busyCount}
          online={online}
          capacity={capacity}
          claimableTaskIds={detail.status === "ready" ? detail.detail?.claimableTaskIds ?? [] : []}
          onSelectTask={onSelectTask}
        />

        <section className="fleet-runtime">
          <h3>Runtime &amp; access</h3>
          {access && <SpaceAccess access={access} worker={worker} />}
          <WorkerFacts worker={worker}/>
        </section>
      </div>
    </article>
  );
}
