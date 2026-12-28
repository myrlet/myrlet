import { Button } from "../../shared/ui/Button";
import { Tooltip } from "../../shared/ui/Tooltip";
import { SpaceAccess, type SpaceAccessProps } from "./SpaceAccess";
import { ModelGlyph } from "./ModelGlyph";
import { WorkerMark } from "./WorkerMark";
import { useTaskCardFacts } from "../../state/TaskCardFacts";
import { MenuItem } from "../../shared/ui/DropdownMenu";
import { ArrowUpRight, Copy, Check, Braces, Pencil, Shield, Terminal, ListChecks, Activity } from "lucide-react";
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
import { formatCount, formatRelativeTime, formatTimestamp, slotLabel, taskStateMeta, type TaskStatusMeta } from "../../format";
import { shortId } from "../../model/shortId";
import { selectTaskPresentation } from "../../model/taskPresentation";
import { workerOsFamily, workerSlots } from "../../model/workerInventory";
import { workerLabel, isWorkerOnline } from "../../model/workerPresence";
import { SlotBar } from "./SlotBar";
import { JsonViewer } from "../../shared/ui/JsonViewer";
import { DetailActionMenu } from "../../shared/ui/DetailActionMenu";
import { WorkerDialog } from "./WorkerDialog";
import { TaskStatusBadge, WorkerStatusBadge } from "../StatusBadge";
import { HarnessGlyph, harnessName } from "./WorkerInventory";
import { WorkerEditForm } from "./WorkerEditForm";
import { Enrollment, WorkerFacts } from "./WorkerFacts";
import { WorkerMetricsSection } from "./WorkerMetricsSection";
import { useWorkerActions } from "./useWorkerActions";
import { useWorkerDetail } from "./useWorkerDetail";

/** Only break down occupancy when every reported claim is present. */
function ClaimCounts({ assignments, busy, online }: {
  assignments: readonly SnapshotTaskSummary[];
  busy: number;
  online: boolean;
}) {
  if (!online || !busy || assignments.length !== busy) return <span className="lane-count">{busy}</span>;
  const groups = new Map<TaskStatusMeta, number>();
  for (const task of assignments) {
    const meta = taskStateMeta(task.status);
    groups.set(meta, (groups.get(meta) ?? 0) + 1);
  }
  return (
    <span className="claim-counts tabular">
      {Array.from(groups, ([meta, count]) => (
        <span key={meta.label}><i style={{ background: `var(--status-${meta.tone}-fg)` }} />{count} {meta.label}</span>
      ))}
    </span>
  );
}

function tierLabel(tier: PermissionTier): string {
  return tier === "owner" ? "Owner" : "Worker";
}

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
  const { observeCard, factsById } = useTaskCardFacts();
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
  const canApprove = canManage && !worker.revoked && worker.approval === "pending";
  const canEdit = canManage && !worker.revoked;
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
              {worker.permissionTier === "owner" ? <Shield size={12} /> : <Terminal size={12} />}{" "}
              {tierLabel(worker.permissionTier)}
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
        <section className="fleet-executions" aria-label="Occupied slots">
          <header className="worker-section-head">
            <span className="worker-section-title">Occupied slots</span>
            <ClaimCounts assignments={assignments} busy={busyCount} online={online} />
          </header>
          {assignments.length === 0 && busyCount === 0 ? (
            <p className="lane-empty">
              No claims
            </p>
          ) : (
            <ul className="worker-slot-list worker-active-task-list">
              {assignments.map((task) => {
                const facts = factsById.get(task.id);
                const model = facts && facts.updatedAtMs >= task.updatedAtMs ? facts.runModel : null;
                const progressState = selectTaskPresentation(task, { factsById }).progress;
                const progress = progressState.knownSteps > 0
                  ? `${formatCount(progressState.completedSteps)}/${formatCount(progressState.knownSteps)}`
                  : null;
                return (
                  <li key={task.id} ref={observeCard} data-task-id={task.id} className="worker-slot-row worker-claim" data-slot={task.slotId ?? undefined}>
                    <span className="worker-slot-identity">
                      <span className="worker-slot-label tabular" title={slotLabel(task.slotId) ?? undefined}>
                        {task.slotId ? <><span className="visually-hidden">Slot </span>{task.slotId.replace(/^slot-/, "")}</> : "—"}
                      </span>
                    </span>
                    <span className="worker-slot-body">
                      <button type="button" className="execution-link" onClick={() => onSelectTask(task.id)}>
                        {task.title}
                      </button>
                      <span className="execution-meta tabular">
                        <TaskStatusBadge state={task.status} />
                        {(task.executorKind || model) && (
                          <span className="claim-fact claim-model">
                            {task.executorKind && (
                              <Tooltip label={`Harness · ${harnessName(task.executorKind)}`}>
                                <button
                                  type="button"
                                  className="slot-harness-glyph"
                                  aria-label={`Harness · ${harnessName(task.executorKind)}`}
                                  onClick={(event) => event.stopPropagation()}
                                >
                                  <HarnessGlyph kind={task.executorKind} />
                                </button>
                              </Tooltip>
                            )}
                            {model && (
                              <Tooltip label={`Model · ${model}`}>
                                <button
                                  type="button"
                                  className="slot-model-glyph"
                                  aria-label={`Model · ${model}`}
                                  onClick={(event) => event.stopPropagation()}
                                >
                                  <ModelGlyph model={model} showTitle={false} />
                                </button>
                              </Tooltip>
                            )}
                          </span>
                        )}
                        {progress && <span className="claim-fact" title={`${progress} steps across rounds`}>
                          <ListChecks size={13} aria-hidden />{progress}<span className="visually-hidden"> steps across rounds</span>
                        </span>}
                        {task.activityCount > 0 && <span className="claim-fact" title={`${task.activityCount} events`}>
                          <Activity size={12} aria-hidden />{task.activityCount}<span className="visually-hidden"> events</span>
                        </span>}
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
              {`${worker.activeTasks - assignments.length} more claims outside the current Snapshot.`}
            </p>
          ) : null}

          {detail.status === "ready" && detail.detail !== null && detail.detail.claimableTaskIds.length > 0 ? (
            <div className="worker-claimable" aria-label="Claimable queue">
              <header className="worker-section-head">
                <span className="worker-section-title">Claimable Queue</span>
                <span className="worker-section-note tabular">{detail.detail.claimableTaskIds.length} ready</span>
              </header>
              <ul className="worker-slot-list worker-active-task-list">
                {detail.detail.claimableTaskIds.slice(0, 6).map((taskId) => {
                  const matched = tasks.find((candidate) => candidate.id === taskId);
                  return (
                    <li key={taskId} className="worker-slot-row">
                      <span className="worker-slot-body">
                        <button type="button" className="execution-link" onClick={() => onSelectTask(taskId)}>
                          {matched?.title ?? shortId(taskId)}
                        </button>
                        <span className="execution-meta tabular">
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
                <p className="worker-section-note">+{detail.detail.claimableTaskIds.length - 6} more claimable Tasks</p>
              ) : null}
            </div>
          ) : null}
        </section>

        <section className="fleet-runtime">
          <h3>Runtime &amp; access</h3>
          {access && <SpaceAccess access={access} worker={worker} />}
          <WorkerFacts worker={worker}/>
        </section>
      </div>
    </article>
  );
}
