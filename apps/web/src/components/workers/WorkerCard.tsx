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

import { Copy, Ellipsis, GitCompareArrows } from "lucide-react";
import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";

import type {
  PermissionTier,
  RotateWorkerResponse,
  SnapshotTaskSummary,
  WorkerDetail,
  WorkerRecord,
} from "../../api/types";
import { formatRelativeTime } from "../../format";
import { useWorkerConfigReview } from "../../state/useWorkerConfigReview";
import { ConfigReview } from "./ConfigReview";
import { WorkerSummary } from "./WorkerSummary";
import { useWorkerActions } from "./useWorkerActions";
import { applyPending, workerPlatform } from "./workerFilters";

export interface WorkerCardProps {
  readonly worker: WorkerRecord;
  readonly defaultExpanded: boolean;
  readonly recentFinishes: readonly SnapshotTaskSummary[];
  readonly assignments: readonly SnapshotTaskSummary[];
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
  assignments,
  recentFinishes,
  defaultExpanded,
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

  const headingId = useId();
  const detailsId = useId();
  const runtimeId = useId();
  const [expanded, setExpanded] = useState(defaultExpanded);
  const [animateFold,setAnimateFold] = useState(false);
  const moreRef = useRef<HTMLDetailsElement>(null);
  const reviewId = useId();
  const [openPanel, setOpenPanel] = useState<"details" | "review" | null>(null);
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
      data-pane-open={expanded} data-animate-fold={animateFold}
    >
      <WorkerSummary
        worker={worker}
        headingId={headingId}
        detailsId={runtimeId}
        assignments={assignments}
        recentFinishes={recentFinishes}
        expanded={expanded}
        onToggleDetails={(pointer) => {
          setAnimateFold(pointer);
          cancel();
          setExpanded(!expanded);
          setOpenPanel(null);
        }}
        appliedSlots={appliedDetail?.appliedConfig?.slots ?? null}
        loading={appliedDetail === null && review.detailError === null}
        unavailable={review.detailError !== null}
      />

      {expanded && <>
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

      <div className="worker-details-top">
        <button className="worker-details-toggle" type="button" aria-controls={openPanel === "details" ? detailsId : undefined} aria-expanded={openPanel === "details"}
          aria-labelledby={`${detailsId}-label`} aria-describedby={`${detailsId}-description`}
          onClick={() => { cancel(); setOpenPanel(openPanel === "details" ? null : "details"); }}>
          <span className="worker-details-title" id={`${detailsId}-label`}>Worker details</span>
          <span className="worker-details-subtitle" id={`${detailsId}-description`}>Identity, permissions and connection diagnostics</span>
          <span className="details-caret" aria-hidden="true">{openPanel === "details" ? "▴" : "▾"}</span>
        </button>
        {openPanel === "details" && canManage && !worker.revoked && <details className="worker-more" ref={moreRef}
            onBlur={(e) => { if (!e.currentTarget.contains(e.relatedTarget)) e.currentTarget.open = false; }}
            onKeyDown={(e) => { if (e.key === "Escape" && e.currentTarget.open) {
              e.preventDefault(); e.stopPropagation(); e.currentTarget.open = false; e.currentTarget.querySelector("summary")?.focus();
            } }}>
            <summary aria-label="More actions" title="More actions"><Ellipsis size={16} /></summary>
            <div className="worker-more-options" onClick={() => { if (moreRef.current) { moreRef.current.open = false; moreRef.current.querySelector("summary")?.focus(); } }}>
              <button type="button" disabled={busy} onClick={() => request("rotate")}>Rotate credential</button>
              {canEditTier && <button type="button" disabled={busy} onClick={() => request(worker.permissionTier === "owner" ? "worker" : "owner")}>Change tier</button>}
              <button className="danger-option" type="button" disabled={busy} onClick={() => request("revoke")}>Revoke</button>
            </div>
          </details>}
      </div>
      {openPanel === "details" && <section id={detailsId} className="worker-detail-content" aria-label="Worker details">
        <dl className="worker-facts">
          <dt>Worker ID</dt><dd className="worker-copy-id"><code>{worker.workerId}</code><button type="button" className="icon-button" title="Copy Worker ID" aria-label="Copy Worker ID" onClick={() => onCopyText("worker ID", worker.workerId)}><Copy size={13}/></button></dd>
          {worker.host && <><dt>Host</dt><dd>{workerPlatform(worker.host.os)} · {worker.host.arch === "aarch64" ? "ARM64" : worker.host.arch.toUpperCase()} · {worker.host.deploymentMode === "container" ? "Container" : "Native"}</dd></>}
          <dt>Permission tier</dt><dd className="worker-tier-value">{worker.permissionTier}</dd>
          <dt>Last Hub contact</dt><dd>{worker.lastSeenAtMs == null ? "Unknown" : formatRelativeTime(worker.lastSeenAtMs)}</dd>
          <dt>Configuration revision</dt><dd>{appliedDetail?.reportedRevision === appliedDetail?.appliedRevision
            ? appliedDetail?.appliedRevision ?? "None" : `Applied ${appliedDetail?.appliedRevision ?? "none"} · Reported ${appliedDetail?.reportedRevision ?? "none"}`}</dd>
          <dt>Connection epoch</dt><dd>{worker.connectionEpoch}</dd>
          <dt>Approval</dt><dd>{worker.approval}</dd>
        </dl>
        {!review.detailError && appliedDetail?.claimableTaskIds !== undefined && (
          <section className="worker-claimable" aria-label="Queued task matches">
            <h4>Queued task matches</h4>
            {appliedDetail.claimableTaskIds.length ? (
              <ul className="mono">
                {appliedDetail.claimableTaskIds.map(taskId => <li key={taskId}>{taskId}</li>)}
              </ul>
            ) : <p>No matches returned in the bounded preview.</p>}
          </section>
        )}
        {canManage && !worker.revoked && (pending === "rotate" || pending === "revoke") && <div className="worker-actions">
          <button type="button" className="button button-sm" disabled={busy} onClick={cancel}>Cancel</button>
          <button type="button" className={`button button-sm ${pending === "revoke" ? "button-danger" : "button-primary"}`} disabled={busy}
            onClick={() => void (pending === "rotate" ? rotate() : revoke())}>{pending === "revoke" ? "Confirm revoke" : "Confirm rotate"}</button>
        </div>}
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
      </section>}
      </>}
    </article>
  );
}
