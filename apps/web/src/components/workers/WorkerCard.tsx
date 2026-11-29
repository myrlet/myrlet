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

import { useEffect, useRef } from "react";

import type { RotateWorkerResponse, WorkerDetail, WorkerRecord } from "../../api/types";
import { formatRelativeTime } from "../../format";
import { useWorkerConfigReview } from "../../state/useWorkerConfigReview";
import { WorkerStatusBadge } from "../StatusBadge";
import { ConfigReview } from "./ConfigReview";
import { SlotTable } from "./WorkerInventory";
import { useWorkerActions } from "./useWorkerActions";
import { applyPending } from "./workerFilters";

export interface WorkerCardProps {
  readonly worker: WorkerRecord;
  /** Read one Worker's detail; revision and report come from that single response. */
  readonly fetchWorkerDetail: (workerId: string) => Promise<WorkerDetail>;
  /** Bumped by the drawer's Refresh so each card reloads its displayed Detail. */
  readonly refreshTick?: number;
  readonly onApproveWorker: (workerId: string) => Promise<void>;
  readonly onApplyWorkerConfig: (workerId: string, revision: number) => Promise<void>;
  readonly onRotateWorker: (workerId: string) => Promise<RotateWorkerResponse>;
  readonly onRevokeWorker: (workerId: string) => Promise<void>;
  readonly onOpenPairing: () => void;
  readonly onCopyText: (label: string, text: string) => void;
}

export function WorkerCard({
  worker,
  fetchWorkerDetail,
  refreshTick = 0,
  onApproveWorker,
  onApplyWorkerConfig,
  onRotateWorker,
  onRevokeWorker,
  onOpenPairing,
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
    review: reloadReview,
    apply,
  } = useWorkerActions({
    workerId: worker.workerId,
    review,
    onApproveWorker,
    onApplyWorkerConfig,
    onRotateWorker,
    onRevokeWorker,
  });

  const host = worker.host;
  const pendingApply = applyPending(worker);
  const canApprove = !worker.revoked && worker.approval === "pending";
  const reviewedRevision = review.reviewed?.revision ?? null;
  // Applied Slots and revisions come from the display Detail, refreshed independently of
  // the review pair. A not-yet-reported inventory is normal; only a request failure errors.
  const appliedDetail = review.detail;

  const { load: loadReview, refresh: refreshDetail } = review;
  /** Whether this card already auto-loaded the report for the current pending cycle. */
  const autoLoadedRef = useRef(false);
  // Populate the report under review once a report is pending, so Apply is actionable.
  // It never replaces an active review, and an explicit Reload failing here must not be
  // retried automatically: that would hide the failure the Admin needs to see.
  useEffect(() => {
    if (!pendingApply) {
      autoLoadedRef.current = false;
      return;
    }
    if (review.reviewed !== null || autoLoadedRef.current) {
      return;
    }
    autoLoadedRef.current = true;
    void loadReview();
  }, [pendingApply, review.reviewed, loadReview]);
  // Keep the display Detail (applied Slots, revisions) fresh on configurationPending
  // changes and on explicit Refresh; this never touches the review pair.
  useEffect(() => {
    void refreshDetail();
  }, [refreshDetail, worker.configurationPending, refreshTick]);

  return (
    <article className="worker-card" data-worker-id={worker.workerId}>
      <header className="worker-card-header">
        <WorkerStatusBadge
          online={worker.online}
          revoked={worker.revoked}
          approval={worker.approval}
        />
        <span className="worker-id mono">{worker.workerId}</span>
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
            {pendingApply || pending === "apply" ? (
              <>
                <button
                  type="button"
                  className="button button-sm"
                  disabled={busy || review.loading}
                  onClick={() => {
                    void reloadReview();
                  }}
                >
                  {review.loading ? "Reloading…" : "Reload report"}
                </button>
                <button
                  type="button"
                  className="button button-sm button-primary"
                  aria-busy={busy ? "true" : undefined}
                  disabled={busy || reviewedRevision === null}
                  onClick={() => {
                    void apply();
                  }}
                >
                  {busy ? "Applying…" : `Apply revision ${reviewedRevision ?? "?"}`}
                </button>
              </>
            ) : null}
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

      {error ?? review.error ? (
        <div className="alert alert-error" role="alert">
          <span>{error ?? review.error}</span>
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
          approval <strong>{worker.approval}</strong>
        </span>
        <span>
          reported{" "}
          <strong className="tabular">
            {appliedDetail?.reportedRevision == null ? "—" : appliedDetail.reportedRevision}
          </strong>
        </span>
        <span>
          applied{" "}
          <strong className="tabular">
            {appliedDetail?.appliedRevision == null ? "—" : appliedDetail.appliedRevision}
          </strong>
        </span>
        <span>
          epoch <strong className="tabular">{worker.connectionEpoch}</strong>
        </span>
        <span>
          last seen <strong>{formatRelativeTime(worker.lastSeenAtMs)}</strong>
        </span>
        <span>
          active Deliveries <strong className="tabular">{worker.activeDeliveries}</strong>
        </span>
        {host ? (
          <span className="mono">
            {host.os} / {host.arch} · {host.deploymentMode}
          </span>
        ) : (
          <span>no inventory reported</span>
        )}
      </div>

      {applyPending(worker) || pending === "apply" ? (
        <ConfigReview
          worker={worker}
          reviewed={review.reviewed}
          appliedDetail={appliedDetail}
          loading={review.loading}
        />
      ) : (
        <SlotTable
          slots={appliedDetail?.appliedConfig?.slots ?? []}
          caption={`Applied Slots for ${worker.workerId}: enabled state, advisory capacity, roles, capabilities, and executors`}
        />
      )}
    </article>
  );
}
