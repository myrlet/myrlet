/**
 * The "Capabilities & Runtime" block of the Worker detail canvas.
 *
 * Capability chips are the deduplicated union of the reported inventory and the
 * Hub-derived unknown names; an unknown name is flagged because it can never
 * match a Task requirement. Runtime facts render mapped labels, never raw enums.
 * Enrollment comes from the separate Admin Worker detail read and states loading
 * or unavailable explicitly rather than guessing.
 */

import type { ReactNode } from "react";

import type { WorkerApprovalStatus, WorkerDetail, WorkerRecord } from "../../api/types";
import { EXECUTOR_KIND_LABELS, formatRelativeTime, formatTimestamp, isUnknownCapability } from "../../format";
import { workerCapabilities, workerExecutors } from "../../model/workerInventory";
import type { WorkerDetailStatus } from "./useWorkerDetail";

const APPROVAL_LABELS: Record<WorkerApprovalStatus, string> = {
  approved: "Approved",
  pending: "Awaiting approval",
  revoked: "Revoked",
};

export interface WorkerFactsProps {
  readonly worker: WorkerRecord;
  readonly detail: WorkerDetail | null;
  readonly detailStatus: WorkerDetailStatus;
  readonly detailError: string | null;
  readonly onRetryDetail: () => void;
}

function enrollment(
  status: WorkerDetailStatus,
  detail: WorkerDetail | null,
): string | ReactNode {
  if (status === "loading") {
    return "Loading…";
  }
  if (status !== "ready") {
    return "Unavailable";
  }
  if (detail?.createdAtMs == null) {
    return "Unavailable";
  }
  return (
    <span title={`Enrolled ${formatTimestamp(detail.createdAtMs)}`}>
      {formatRelativeTime(detail.createdAtMs)}
    </span>
  );
}

export function WorkerFacts({
  worker,
  detail,
  detailStatus,
  detailError,
  onRetryDetail,
}: WorkerFactsProps) {
  const executors = workerExecutors(worker);
  const labels = [
    ...new Set([...workerCapabilities(worker), ...worker.unknownCapabilities]),
  ].sort();

  return (
    <section className="worker-runtime" aria-label="Capabilities and runtime">
      <header className="worker-section-head">
        <span className="worker-section-title">Capabilities &amp; Runtime</span>
        {labels.length > 0 ? (
          <span className="worker-section-note tabular">{labels.length} total</span>
        ) : null}
      </header>

      {labels.length > 0 ? (
        <ul className="worker-capability-chips" aria-label="Reported capabilities">
          {labels.map((label) => {
            const unknown = isUnknownCapability(label, worker.unknownCapabilities);
            return (
              <li key={label} className="capability-chip" data-unknown={unknown ? "true" : undefined}>
                {label}
                {unknown ? <span className="capability-flag">unknown</span> : null}
              </li>
            );
          })}
        </ul>
      ) : (
        <p className="worker-section-empty">None reported</p>
      )}

      <dl className="worker-runtime-list">
        <dt>Executors</dt>
        <dd>
          {executors.length === 0 ? (
            <span className="cell-empty">—</span>
          ) : (
            <span className="capability-list">
              {executors.map((executor, index) => (
                <span
                  className="capability-chip"
                  key={executor.kind}
                  title={
                    index === 0
                      ? `${EXECUTOR_KIND_LABELS[executor.kind]} (default)`
                      : EXECUTOR_KIND_LABELS[executor.kind]
                  }
                >
                  {EXECUTOR_KIND_LABELS[executor.kind]}
                  {index === 0 ? <span className="cell-muted"> · default</span> : null}
                  <span className="cell-muted">
                    {" · "}
                    {executor.models.length === 0
                      ? "Harness default model"
                      : executor.models.join(", ")}
                  </span>
                </span>
              ))}
            </span>
          )}
        </dd>
        <dt>Roles</dt>
        <dd>{worker.roles.length === 0 ? "—" : worker.roles.join(", ")}</dd>
        <dt>Approval</dt>
        <dd>{APPROVAL_LABELS[worker.approval]}</dd>
        <dt>Enrollment</dt>
        <dd data-worker-detail="enrolled">{enrollment(detailStatus, detail)}</dd>
      </dl>

      {detailStatus === "loading" ? (
        <p className="field-hint" role="status">
          Loading Worker detail…
        </p>
      ) : null}

      {detailStatus === "unavailable" ? (
        <div className="alert alert-error" role="alert">
          <span>
            Worker details unavailable
            {detailError ? `: ${detailError}` : "."}
          </span>
          <button type="button" className="button button-sm" onClick={onRetryDetail}>
            Retry
          </button>
        </div>
      ) : null}
    </section>
  );
}
