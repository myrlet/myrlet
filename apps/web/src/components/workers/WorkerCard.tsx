/**
 * One enrolled Worker: live trust state, credential lifecycle, and its Slots.
 *
 * The card is the presentation surface for `useWorkerActions`, which owns the
 * armed confirmation, the in-flight flag, honest error wording, and the once-shown
 * rotated credential. The report under review comes from `useWorkerConfigReview`,
 * which binds the displayed body to the exact revision Apply submits. Applied Slots and
 * revisions come from a separately refreshed Detail read; the review pair under inspection
 * stays frozen until the Admin reloads or applies it.
 */

import { ArrowLeft, GitCompareArrows, SlidersHorizontal } from "lucide-react";
import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";

import type {
  PermissionTier,
  RotateWorkerResponse,
  WorkerDetail,
  WorkerRecord,
} from "../../api/types";
import { formatRelativeTime } from "../../format";
import { useWorkerConfigReview } from "../../state/useWorkerConfigReview";
import { ConfigReview } from "./ConfigReview";
import { SlotLedger } from "./WorkerInventory";
import { WorkerSummary } from "./WorkerSummary";
import { useWorkerActions } from "./useWorkerActions";
import { applyPending, defaultWorkerName } from "./workerFilters";

export interface WorkerCardProps {
  readonly worker: WorkerRecord;
  readonly canManage: boolean;
  /** Read one Worker's detail; revision and report come from that single response. */
  readonly fetchWorkerDetail: (workerId: string) => Promise<WorkerDetail>;
  /** Bumped by the drawer's Refresh so each card reloads its displayed Detail. */
  readonly refreshTick?: number;
  readonly onApproveWorker: (workerId: string) => Promise<void>;
  readonly onApplyWorkerConfig: (workerId: string, revision: number) => Promise<void>;
  readonly onRotateWorker: (workerId: string) => Promise<RotateWorkerResponse>;
  readonly onRevokeWorker: (workerId: string) => Promise<void>;
  readonly onUpdateWorkerPermissionTier?: (workerId: string, tier: PermissionTier) => Promise<void>;
  readonly onCopyText: (label: string, text: string) => void;
}

export function WorkerCard({
  worker,
  canManage,
  fetchWorkerDetail,
  refreshTick = 0,
  onApproveWorker,
  onApplyWorkerConfig,
  onRotateWorker,
  onRevokeWorker,
  onUpdateWorkerPermissionTier,
  onCopyText,
}: WorkerCardProps) {
  const review = useWorkerConfigReview({
    workerId: worker.workerId,
    fetchDetail: fetchWorkerDetail,
  });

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
    updatePermissionTier,
    review: reloadReview,
    apply,
  } = useWorkerActions({
    workerId: worker.workerId,
    review,
    onApproveWorker,
    onApplyWorkerConfig,
    onRotateWorker,
    onRevokeWorker,
    onUpdateWorkerPermissionTier,
  });

  const name = defaultWorkerName(worker);
  const headingId = useId();
  const inventoryId = useId();
  const detailsId = useId();
  const reviewId = useId();
  const [openPanel, setOpenPanel] = useState<"inventory" | "details" | "review" | null>(null);
  const reviewTriggerRef = useRef<HTMLButtonElement>(null);
  const reviewHeadingRef = useRef<HTMLHeadingElement>(null);
  const restoreReviewFocus = useRef(false);
  useLayoutEffect(() => {
    if (openPanel === "review") reviewHeadingRef.current?.focus();
    else if (restoreReviewFocus.current) {
      reviewTriggerRef.current?.focus();
      restoreReviewFocus.current = false;
    }
  }, [openPanel]);
  const pendingApply = !worker.revoked && applyPending(worker);
  const canApprove = canManage && !worker.revoked && worker.approval === "pending";
  const reviewedRevision = review.reviewed?.revision ?? null;
  // Applied Slots and revisions come from the display Detail, refreshed independently of
  // the review pair. A not-yet-reported inventory is normal; only a request failure errors.
  const appliedDetail = review.detail;
  const slots = appliedDetail?.appliedConfig?.slots ?? [];
  const enabledSlots = slots.filter((slot) => slot.enabled);
  const claimableTaskIds = appliedDetail?.claimableTaskIds;
  const canEditTier = canManage && !worker.revoked && onUpdateWorkerPermissionTier !== undefined;
  const targetTier = pending === "worker" || pending === "owner" ? pending : null;
  const cardError = error ?? review.error ?? review.detailError;

  const { refresh: refreshDetail } = review;
  // Keep the display Detail (applied Slots, revisions) fresh on configurationPending
  // changes and on explicit Refresh; this never touches the review pair.
  useEffect(() => {
    void refreshDetail();
  }, [refreshDetail, worker.approval, worker.configurationPending, refreshTick]);

  useEffect(() => {
    if (!pendingApply && openPanel === "review") setOpenPanel(null);
  }, [openPanel, pendingApply]);

  return (
    <article
      className="worker-equipment-card"
      aria-labelledby={headingId}
      data-worker-id={worker.workerId}
      data-pane-open={openPanel === "inventory" || openPanel === "details" || (openPanel === "review" && pendingApply)}
    >
      <WorkerSummary
        worker={worker}
        headingId={headingId}
        inventoryId={inventoryId}
        expanded={openPanel === "inventory"}
        onToggleInventory={() => {
          cancel();
          const opening = openPanel !== "inventory";
          setOpenPanel(opening ? "inventory" : null);
        }}
        appliedSlots={appliedDetail?.appliedConfig?.slots ?? null}
        loading={appliedDetail === null && review.detailError === null}
        unavailable={review.detailError !== null}
      />

      {canApprove || (pendingApply && openPanel !== "review") ? (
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
          {pendingApply && openPanel !== "review" && (
            <button
              ref={reviewTriggerRef}
              type="button"
              className="button button-sm worker-review-trigger"
              aria-expanded={false}
              aria-controls={reviewId}
              disabled={busy}
              onClick={() => {
                cancel();
                setOpenPanel("review");
                void reloadReview();
              }}
            >
              <GitCompareArrows size={13} aria-hidden="true" />
              Review changes
            </button>
          )}
        </div>
      ) : null}
      {cardError ? (
        <div className="alert alert-error" role="alert"><span>{cardError}</span></div>
      ) : null}

      <section
        id={inventoryId}
        className="worker-inventory-inspect"
        aria-label={`Applied inventory for ${name}`}
        hidden={openPanel !== "inventory"}
      >
        {openPanel === "inventory" && (
          <>
            <div className="worker-inventory-heading">
              <div>
                <h4>{worker.revoked ? "Last applied Slots" : "Applied Slots"}</h4>
                {appliedDetail?.appliedConfig ? <span>{enabledSlots.length} of {slots.length} enabled</span> : null}
              </div>
              <button
                type="button"
                className="button button-sm worker-card-details"
                aria-controls={detailsId}
                onClick={() => setOpenPanel("details")}
              >
                <SlidersHorizontal size={13} aria-hidden="true" /> Details
              </button>
            </div>
            {review.detailError ? (
              <p className="detail-empty">Inventory unavailable.</p>
            ) : appliedDetail === null ? (
              <p className="detail-empty">Loading inventory…</p>
            ) : appliedDetail.appliedConfig === null ? (
              <p className="detail-empty">No configuration applied.</p>
            ) : (
              <SlotLedger slots={slots} caption={`Applied Slots for ${name}`} />
            )}
          </>
        )}
      </section>

      <section id={reviewId} className="worker-review-panel" aria-label="Configuration review" hidden={!pendingApply || openPanel !== "review"}>
        {pendingApply && openPanel === "review" ? (
          <>
            <header className="review-header">
              <h4 ref={reviewHeadingRef} tabIndex={-1}>Configuration review</h4>
              <button type="button" className="button button-sm" disabled={busy} onClick={() => {
                restoreReviewFocus.current = true;
                cancel();
                review.clear();
                setOpenPanel(null);
              }}>Exit review</button>
            </header>
            <ConfigReview
              reviewed={review.reviewed}
              appliedDetail={appliedDetail}
              loading={review.loading}
            />
            <div className="worker-actions">
              <button type="button" className="button button-sm" disabled={busy || review.loading} onClick={() => void reloadReview()}>
                {review.loading ? "Reloading…" : "Reload report"}
              </button>
              {canManage && <button
                type="button"
                className="button button-sm button-primary"
                disabled={busy || review.loading || reviewedRevision === null || !appliedDetail}
                onClick={() => void apply()}
              >
                {busy && !review.loading ? "Applying…" : reviewedRevision === null ? "Apply configuration" : `Apply revision ${reviewedRevision}`}
              </button>}
            </div>
          </>
        ) : null}
      </section>

      <section id={detailsId} className="worker-detail-content" aria-label="Worker details" hidden={openPanel !== "details"}>
        <div className="worker-inventory-heading">
          <h4>Worker details</h4>
          <button
            type="button"
            className="button button-sm worker-card-details"
            aria-controls={inventoryId}
            onClick={() => setOpenPanel("inventory")}
          >
            <ArrowLeft size={13} aria-hidden="true" /> Slots
          </button>
        </div>
        <div className="worker-identity">
          <dl className="worker-technical">
            <div><dt>Worker ID</dt><dd className="mono">{worker.workerId}</dd></div>
            {worker.host && (
              <div>
                <dt>Host</dt>
                <dd>{worker.host.os} · {worker.host.arch} · {worker.host.deploymentMode === "container" ? "Container" : "Native"}</dd>
              </div>
            )}
            <div><dt>Connection epoch</dt><dd>{worker.connectionEpoch}</dd></div>
            <div><dt>Approval</dt><dd>{worker.approval}</dd></div>
            <div><dt>Permission tier</dt><dd>{worker.permissionTier}</dd></div>
            <div><dt>Last seen</dt><dd>{formatRelativeTime(worker.lastSeenAtMs)}</dd></div>
            <div><dt>Reported revision</dt><dd>{appliedDetail?.reportedRevision ?? "—"}</dd></div>
            <div><dt>Applied revision</dt><dd>{appliedDetail?.appliedRevision ?? "—"}</dd></div>
          </dl>
          <button
            type="button"
            className="button button-sm"
            onClick={() => onCopyText("worker ID", worker.workerId)}
          >
            Copy ID
          </button>
        </div>

        {appliedDetail?.appliedConfig?.slots.length ? (
          <section className="worker-claimable" aria-label="Slot roles and capacity">
            <h4>Slot roles and capacity</h4>
            <ul className="worker-slot-specs">
              {appliedDetail.appliedConfig.slots.map((slot) => (
                <li key={slot.slotId}>
                  <strong className="mono">{slot.slotId}</strong>
                  <span>{slot.roles.join(", ") || "No roles"}</span>
                  <span>Advisory capacity: {slot.advisoryCapacity ?? "Unknown"}</span>
                </li>
              ))}
            </ul>
          </section>
        ) : null}

        {!review.detailError && claimableTaskIds !== undefined ? (
          <section className="worker-claimable" aria-label="Queued task matches">
            <h4>Queued task matches</h4>
            {claimableTaskIds.length ? (
              <>
                <p>Preview from the first 50 queued tasks.</p>
                <ul className="mono">
                  {claimableTaskIds.map((taskId) => <li key={taskId}>{taskId}</li>)}
                </ul>
              </>
            ) : <p>No matches returned in the bounded preview.</p>}
          </section>
        ) : null}

        {!canManage || worker.revoked ? null : (
          <div className="worker-actions">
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
            {canEditTier && targetTier === null ? (
              <button
                type="button"
                className="button button-sm"
                disabled={busy || pending !== null}
                onClick={() => request(worker.permissionTier === "owner" ? "worker" : "owner")}
              >
                Change tier
              </button>
            ) : null}
          </div>
        )}

        {canManage && !worker.revoked && pending === "revoke" ? (
          <div className="alert alert-error" role="alert">
            <span>
              Revoking disconnects this Worker immediately and its stored credential stops working.
              This cannot be undone; pair the host again to reconnect.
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
              Import it on the host with <span className="mono">worker credential-import</span>.
            </span>
          </div>
        ) : null}

        {canEditTier && targetTier !== null ? (
          <div className="worker-permissions">
            <span className="field-hint">
              {targetTier === "owner"
                ? "Owner credentials can read and coordinate Tasks across the Hub."
                : "Worker credentials can read assigned Tasks and directly related summaries."}
            </span>
            <button type="button" className="button button-sm" disabled={busy} onClick={cancel}>
              Cancel tier change
            </button>
            <button
              type="button"
              className="button button-sm button-primary"
              disabled={busy}
              onClick={() => void updatePermissionTier(targetTier)}
            >
              {busy ? "Updating…" : `Set tier to ${targetTier}`}
            </button>
          </div>
        ) : null}
      </section>
    </article>
  );
}
