/**
 * The fact grid shown under Worker Details.
 *
 * Snapshot-backed identity facts render immediately. Enrollment, credential
 * rotation, and claimable Task count come from the separate Admin Worker detail
 * read and state loading/unavailable explicitly rather than guessing.
 */

import { Copy } from "lucide-react";

import type { PermissionTier, WorkerApprovalStatus, WorkerDetail, WorkerRecord } from "../../api/types";
import { formatRelativeTime, formatTimestamp } from "../../format";
import { workerLabel } from "../../model/workerPresence";
import type { WorkerDetailStatus } from "./useWorkerDetail";

const APPROVAL_LABELS: Record<WorkerApprovalStatus, string> = {
  approved: "Approved",
  pending: "Awaiting approval",
  revoked: "Revoked",
};

const TIER_LABELS: Record<PermissionTier, string> = {
  owner: "Owner",
  worker: "Worker",
};

export interface WorkerFactsProps {
  readonly worker: WorkerRecord;
  readonly detail: WorkerDetail | null;
  readonly detailStatus: WorkerDetailStatus;
  readonly detailError: string | null;
  readonly onCopyText: (label: string, text: string) => void;
  readonly onRetryDetail: () => void;
}

function timeValue(
  status: WorkerDetailStatus,
  value: number | null | undefined,
  missingLabel: string,
  titlePrefix: string,
) {
  if (status === "loading") {
    return "Loading…";
  }
  if (status !== "ready") {
    return "Unavailable";
  }
  if (value == null) {
    return missingLabel;
  }
  return (
    <span title={`${titlePrefix} ${formatTimestamp(value)}`}>
      {formatRelativeTime(value)}
    </span>
  );
}

function countValue(status: WorkerDetailStatus, detail: WorkerDetail | null): string | number {
  if (status === "loading") {
    return "Loading…";
  }
  if (status !== "ready" || detail === null) {
    return "Unavailable";
  }
  return detail.claimableTaskIds.length;
}

export function WorkerFacts({
  worker,
  detail,
  detailStatus,
  detailError,
  onCopyText,
  onRetryDetail,
}: WorkerFactsProps) {
  return (
    <>
      <dl className="worker-facts">
        <dt>Worker ID</dt>
        <dd className="worker-copy-id">
          <code>{worker.workerId}</code>
          <button
            type="button"
            className="icon-button"
            title="Copy Worker ID"
            aria-label="Copy Worker ID"
            onClick={() => onCopyText("worker ID", worker.workerId)}
          >
            <Copy size={13} />
          </button>
        </dd>
        <dt>Display name</dt>
        <dd>{workerLabel(worker)}</dd>
        <dt>Roles</dt>
        <dd>{worker.roles.length === 0 ? "—" : worker.roles.join(", ")}</dd>
        <dt>Permission tier</dt>
        <dd>{TIER_LABELS[worker.permissionTier]}</dd>
        <dt>Last Hub contact</dt>
        <dd>
          {worker.lastSeenAtMs == null ? "Unknown" : formatRelativeTime(worker.lastSeenAtMs)}
        </dd>
        <dt>Approval</dt>
        <dd>{APPROVAL_LABELS[worker.approval]}</dd>
        <dt>Enrolled</dt>
        <dd data-worker-detail="enrolled">
          {timeValue(detailStatus, detail?.createdAtMs, "Unavailable", "Enrolled")}
        </dd>
        <dt>Credential rotated</dt>
        <dd data-worker-detail="rotated">
          {timeValue(
            detailStatus,
            detail?.rotatedAtMs,
            "Not rotated or unknown",
            "Credential rotated",
          )}
        </dd>
        <dt>Claimable tasks</dt>
        <dd data-worker-detail="claimable">{countValue(detailStatus, detail)}</dd>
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
    </>
  );
}
