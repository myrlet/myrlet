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

import { useState } from "react";
import { Pencil } from "lucide-react";

import type {
  PermissionTier,
  RotateWorkerResponse,
  WorkerRecord,
  WorkerUpdateRequest,
} from "../../api/types";
import { formatRelativeTime } from "../../format";
import { workerLabel } from "../../model/workerPresence";
import { WorkerStatusBadge } from "../StatusBadge";
import { InventorySummary } from "./WorkerInventory";
import { useWorkerActions } from "./useWorkerActions";

export interface WorkerCardProps {
  readonly worker: WorkerRecord;
  readonly onApproveWorker: (workerId: string) => Promise<void>;
  readonly onRotateWorker: (workerId: string) => Promise<RotateWorkerResponse>;
  readonly onRevokeWorker: (workerId: string) => Promise<void>;
  readonly onUpdateWorker: (
    workerId: string,
    request: WorkerUpdateRequest,
  ) => Promise<WorkerRecord>;
  readonly onOpenPairing: () => void;
  readonly onCopyText: (label: string, text: string) => void;
}

const TIERS: readonly { readonly value: PermissionTier; readonly label: string }[] = [
  { value: "worker", label: "worker" },
  { value: "owner", label: "owner" },
];

export function WorkerCard({
  worker,
  onApproveWorker,
  onRotateWorker,
  onRevokeWorker,
  onUpdateWorker,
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

  const [editing, setEditing] = useState(false);
  const [draftName, setDraftName] = useState(worker.name ?? "");
  const [draftRoles, setDraftRoles] = useState(worker.roles.join(", "));
  const [draftTier, setDraftTier] = useState<PermissionTier>(worker.permissionTier);

  const canApprove = !worker.revoked && worker.approval === "pending";
  const displayName = workerLabel(worker);

  const openEdit = (): void => {
    setDraftName(worker.name ?? "");
    setDraftRoles(worker.roles.join(", "));
    setDraftTier(worker.permissionTier);
    setEditing(true);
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
      setEditing(false);
    }
  };

  return (
    <article className="worker-card" data-worker-id={worker.workerId}>
      <header className="worker-card-header">
        <WorkerStatusBadge
          online={worker.online}
          revoked={worker.revoked}
          approval={worker.approval}
        />
        <span className="worker-id mono">{displayName}</span>
        {worker.name ? (
          <span className="worker-id mono cell-muted" title="Worker ID">
            {worker.workerId}
          </span>
        ) : null}
        {worker.revoked ? (
          <button type="button" className="button button-sm" onClick={onOpenPairing}>
            Pair again
          </button>
        ) : (
          <span className="worker-actions">
            {canApprove ? (
              <button
                type="button"
                className="button button-sm"
                aria-label={`Approve ${worker.workerId}`}
                disabled={busy}
                onClick={() => {
                  void approve();
                }}
              >
                Approve
              </button>
            ) : null}
            <button
              type="button"
              className="button button-sm"
              aria-expanded={editing}
              disabled={busy}
              onClick={() => (editing ? setEditing(false) : openEdit())}
            >
              <Pencil size={11} aria-hidden="true" />
              <span>{editing ? "Close edit" : "Edit attributes"}</span>
            </button>
            {pending === "rotate" ? (
              <>
                <button type="button" className="button button-sm" disabled={busy} onClick={cancel}>
                  Cancel
                </button>
                <button
                  type="button"
                  className="button button-sm button-primary"
                  aria-busy={busy ? "true" : undefined}
                  disabled={busy}
                  onClick={() => {
                    void rotate();
                  }}
                >
                  {busy ? "Rotating…" : "Confirm rotate"}
                </button>
              </>
            ) : (
              <button
                type="button"
                className="button button-sm"
                disabled={busy}
                onClick={() => request("rotate")}
              >
                Rotate credential
              </button>
            )}
            {pending === "revoke" ? (
              <>
                <button type="button" className="button button-sm" disabled={busy} onClick={cancel}>
                  Cancel
                </button>
                <button
                  type="button"
                  className="button button-sm button-danger"
                  aria-busy={busy ? "true" : undefined}
                  disabled={busy}
                  onClick={() => {
                    void revoke();
                  }}
                >
                  {busy ? "Revoking…" : "Confirm revoke"}
                </button>
              </>
            ) : (
              <button
                type="button"
                className="button button-sm"
                disabled={busy}
                onClick={() => request("revoke")}
              >
                Revoke
              </button>
            )}
          </span>
        )}
      </header>

      {pending === "revoke" ? (
        <div className="alert alert-error" role="alert">
          <span>
            Revoking disconnects this Worker immediately and its stored credential stops working.
            This cannot be undone; pair the host again to reconnect.
          </span>
        </div>
      ) : null}

      {error ? (
        <div className="alert alert-error" role="alert">
          <span>{error}</span>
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
            Pending approval: this Worker is connected and reporting, but the Hub schedules no
            work to it until an Admin approves it.
          </span>
        </div>
      ) : null}

      <div className="worker-meta">
        <span>
          tier <strong>{worker.permissionTier}</strong>
        </span>
        <span>
          roles <strong>{worker.roles.length === 0 ? "—" : worker.roles.join(", ")}</strong>
        </span>
        <span>
          approval <strong>{worker.approval}</strong>
        </span>
        <span>
          last seen <strong>{formatRelativeTime(worker.lastSeenAtMs)}</strong>
        </span>
      </div>

      {editing ? (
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
              onClick={() => setEditing(false)}
            >
              Cancel
            </button>
          </div>
        </form>
      ) : null}

      <InventorySummary worker={worker} />
    </article>
  );
}
