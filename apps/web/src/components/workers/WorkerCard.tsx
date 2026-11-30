/**
 * One enrolled Worker: live trust state, Hub-stored display attributes, the flat
 * reported inventory, and credential lifecycle.
 *
 * The card is the presentation surface for `useWorkerActions`, which owns the
 * armed confirmation, the in-flight flag, honest error wording, and the once-shown
 * rotated credential. Attributes (permission tier, display name, roles) are an
 * Admin edit through `PATCH /v1/workers/{id}`; the draft is local to this card.
 * Inventory is shown verbatim: a capability the Hub does not list is flagged.
 */

import { ChevronDown, Ellipsis, ListFilter, Pencil } from "lucide-react";
import { useId, useRef, useState } from "react";

import type {
  PermissionTier,
  RotateWorkerResponse,
  SnapshotTaskSummary,
  WorkerDetail,
  WorkerRecord,
  WorkerUpdateRequest,
  WorkerUpdateResponse,
} from "../../api/types";
import { WorkerFacts } from "./WorkerFacts";
import { InventorySummary } from "./WorkerInventory";
import { WorkerSummary } from "./WorkerSummary";
import { useWorkerActions } from "./useWorkerActions";
import { useWorkerDetail } from "./useWorkerDetail";

export interface WorkerCardProps {
  readonly worker: WorkerRecord;
  readonly defaultExpanded: boolean;
  readonly recentFinishes: readonly SnapshotTaskSummary[];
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
  /** Focus the workspace on this Worker's Tasks. */
  readonly onFocusWorker?: (workerId: string) => void;
  /** This Worker is the current workspace focus. */
  readonly focused?: boolean;
  readonly onOpenPairing: () => void;
  readonly onCopyText: (label: string, text: string) => void;
}

const TIERS: readonly { readonly value: PermissionTier; readonly label: string }[] = [
  { value: "worker", label: "worker" },
  { value: "owner", label: "owner" },
];

export function WorkerCard({
  worker,
  assignments,
  recentFinishes,
  defaultExpanded,
  canManage,
  onApproveWorker,
  onRotateWorker,
  onRevokeWorker,
  onUpdateWorker,
  onFetchWorkerDetail,
  onSelectTask,
  onFocusWorker,
  focused = false,
  onOpenPairing,
  onCopyText,
}: WorkerCardProps) {
  const { pending, busy, error, rotatedCredential, request, cancel, rotate, revoke, approve, update } =
    useWorkerActions({
      workerId: worker.workerId,
      onApproveWorker,
      onRotateWorker,
      onRevokeWorker,
      onUpdateWorker,
    });
  const workerDetail = useWorkerDetail(worker.workerId, onFetchWorkerDetail);

  const headingId = useId();
  const detailsId = useId();
  const runtimeId = useId();
  const moreRef = useRef<HTMLDetailsElement>(null);
  const [expanded, setExpanded] = useState(defaultExpanded);
  const [animateFold, setAnimateFold] = useState(false);
  const [openPanel, setOpenPanel] = useState<"details" | "edit" | null>(null);

  const [draftName, setDraftName] = useState(worker.name ?? "");
  const [draftRoles, setDraftRoles] = useState(worker.roles.join(", "));
  const [draftTier, setDraftTier] = useState<PermissionTier>(worker.permissionTier);

  const canApprove = canManage && !worker.revoked && worker.approval === "pending";

  const openEdit = (): void => {
    setDraftName(worker.name ?? "");
    setDraftRoles(worker.roles.join(", "));
    setDraftTier(worker.permissionTier);
    cancel();
    setOpenPanel(openPanel === "edit" ? null : "edit");
  };

  const saveEdit = async (): Promise<void> => {
    const name = draftName.trim();
    const roles = draftRoles
      .split(",")
      .map((role) => role.trim())
      .filter((role) => role !== "");
    const request_: WorkerUpdateRequest = { roles };
    if (name !== "") {
      request_.name = name;
    }
    if (draftTier !== worker.permissionTier) {
      request_.permissionTier = draftTier;
    }
    if (await update(request_)) {
      setOpenPanel(null);
    }
  };

  return (
    <article
      className="worker-equipment-card"
      aria-labelledby={headingId}
      data-worker-id={worker.workerId}
      data-pane-open={expanded}
      data-animate-fold={animateFold}
    >
      <WorkerSummary
        worker={worker}
        headingId={headingId}
        detailsId={runtimeId}
        assignments={assignments}
        recentFinishes={recentFinishes}
        expanded={expanded}
        onSelectTask={onSelectTask}
        onToggleDetails={(pointer) => {
          setAnimateFold(pointer);
          cancel();
          setExpanded(!expanded);
          setOpenPanel(null);
        }}
      />

      {expanded && (
        <>
          <div className="worker-inline-actions">
            {canApprove && (
              <button
                type="button"
                className="button button-sm"
                aria-label={`Approve ${worker.workerId}`}
                disabled={busy}
                onClick={() => void approve()}
              >
                Approve worker
              </button>
            )}
            {worker.revoked ? (
              <button type="button" className="button button-sm" onClick={onOpenPairing}>
                Pair again
              </button>
            ) : (
              canManage && (
                <>
                  <button
                    type="button"
                    className="button button-sm"
                    aria-expanded={openPanel === "edit"}
                    disabled={busy}
                    onClick={openEdit}
                  >
                    <Pencil size={12} aria-hidden="true" />
                    <span>{openPanel === "edit" ? "Close edit" : "Edit attributes"}</span>
                  </button>
                  {onFocusWorker === undefined ? null : (
                    <button
                      type="button"
                      className="button button-sm"
                      data-active={focused}
                      aria-pressed={focused}
                      title="Show this Worker's Tasks in the workspace"
                      onClick={() => onFocusWorker(worker.workerId)}
                    >
                      <ListFilter size={12} aria-hidden="true" />
                      <span>View tasks</span>
                    </button>
                  )}
                </>
              )
            )}
            {canManage && !worker.revoked && (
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
                  <Ellipsis size={16} />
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
            )}
          </div>

          {openPanel === "edit" && canManage && !worker.revoked && (
            <form
              className="worker-edit-form"
              aria-label={`Edit attributes for ${worker.workerId}`}
              onSubmit={(event) => {
                event.preventDefault();
                void saveEdit();
              }}
            >
              <div className="worker-edit-grid">
                <label className="field">
                  <span className="field-label">Display name</span>
                  <input
                    className="input"
                    value={draftName}
                    maxLength={64}
                    placeholder={worker.workerId}
                    onChange={(event) => setDraftName(event.target.value)}
                  />
                </label>
                <label className="field">
                  <span className="field-label">Roles (comma separated)</span>
                  <input
                    className="input"
                    value={draftRoles}
                    placeholder="coding, build"
                    onChange={(event) => setDraftRoles(event.target.value)}
                  />
                </label>
              </div>
              <div className="field">
                <span className="field-label">Permission tier</span>
                <div className="filter-pills" role="group" aria-label="Permission tier">
                  {TIERS.map((tier) => (
                    <button
                      key={tier.value}
                      type="button"
                      className="filter-pill"
                      data-active={draftTier === tier.value}
                      aria-pressed={draftTier === tier.value}
                      onClick={() => setDraftTier(tier.value)}
                    >
                      {tier.label}
                    </button>
                  ))}
                </div>
                <span className="field-hint">
                  The <span className="mono">admin</span> tier is never assigned to a Worker.
                </span>
              </div>
              <div className="worker-edit-actions">
                <button
                  type="submit"
                  className="button button-sm button-primary"
                  aria-busy={busy ? "true" : undefined}
                  disabled={busy}
                >
                  {busy ? "Saving…" : "Save attributes"}
                </button>
                <button
                  type="button"
                  className="button button-sm"
                  disabled={busy}
                  onClick={() => setOpenPanel(null)}
                >
                  Cancel
                </button>
              </div>
            </form>
          )}

          {error ? (
            <div className="alert alert-error" role="alert">
              <span>{error}</span>
            </div>
          ) : null}

          <div className="worker-details-top">
            <button
              className="worker-details-toggle"
              type="button"
              aria-controls={openPanel === "details" ? detailsId : undefined}
              aria-expanded={openPanel === "details"}
              aria-labelledby={`${detailsId}-label`}
              aria-describedby={`${detailsId}-description`}
              onClick={() => {
                const opening = openPanel !== "details";
                cancel();
                setOpenPanel(opening ? "details" : null);
                if (opening) {
                  void workerDetail.loadOnce();
                }
              }}
            >
              <span className="worker-details-title" id={`${detailsId}-label`}>
                Worker details
              </span>
              <span className="worker-details-subtitle" id={`${detailsId}-description`}>
                Identity, permissions and connection diagnostics
              </span>
              <ChevronDown className="details-caret" size={14} aria-hidden="true" />
            </button>
          </div>

          {openPanel === "details" && (
            <section id={detailsId} className="worker-detail-content" aria-label="Worker details">
              <WorkerFacts
                worker={worker}
                detail={workerDetail.detail}
                detailStatus={workerDetail.status}
                detailError={workerDetail.error}
                onCopyText={onCopyText}
                onRetryDetail={() => {
                  void workerDetail.retry();
                }}
              />

              {canManage && !worker.revoked && (pending === "rotate" || pending === "revoke") && (
                <div className="worker-actions">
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
              )}
              {canManage && !worker.revoked && pending === "revoke" ? (
                <div className="alert alert-error" role="alert">
                  <span>
                    Revoking disconnects this Worker immediately and its stored credential stops
                    working. This cannot be undone; pair the host again to reconnect.
                  </span>
                </div>
              ) : null}

              {canManage && !worker.revoked && rotatedCredential ? (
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
                    Import it on the host with{" "}
                    <span className="mono">worker credential-import</span>.
                  </span>
                </div>
              ) : null}

              {worker.approval === "pending" ? (
                <div className="alert alert-info" role="status">
                  <span>
                    This Worker is connected and reporting, but the Hub schedules no work to it
                    until an Admin approves it.
                  </span>
                </div>
              ) : null}
            </section>
          )}

          <InventorySummary worker={worker} />
        </>
      )}
    </article>
  );
}
