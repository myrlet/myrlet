/**
 * Worker Detail Drawer sections D, E, and F:
 * D. Execution Backends & Models (grouped by Harness, showing reported models)
 * E. Capabilities & Roles
 * F. Enrollment & Access (secondary administrative metadata)
 */

import type { WorkerApprovalStatus, WorkerDetail, WorkerRecord } from "../../api/types";
import {
  EXECUTOR_KIND_LABELS,
  formatRelativeTime,
  formatTimestamp,
  isUnknownCapability,
} from "../../format";
import { workerCapabilities, workerExecutors } from "../../model/workerInventory";
import { HarnessGlyph } from "./WorkerInventory";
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

export function WorkerFacts({
  worker,
  detail,
  detailStatus,
  detailError,
  onRetryDetail,
}: WorkerFactsProps) {
  const executors = workerExecutors(worker);
  const capabilities = [
    ...new Set([...workerCapabilities(worker), ...worker.unknownCapabilities]),
  ].sort();

  return (
    <>
      {/* D. Execution Backends & Models */}
      <section className="worker-drawer-section" aria-label="Execution backends">
        <header className="worker-section-head">
          <span className="worker-section-title">Execution Backends</span>
          {executors.length > 0 ? (
            <span className="worker-section-note tabular">{executors.length}</span>
          ) : null}
        </header>
        {executors.length === 0 ? (
          <p className="worker-section-empty">No execution backends reported.</p>
        ) : (
          <ul className="worker-backend-list" aria-label="Reported harnesses">
            {executors.map((executor, index) => {
              const { kind, models } = executor;
              const isDefault = index === 0;
              const isProcess = kind === "process";
              return (
                <li key={kind} className="worker-backend-item worker-backend-row">
                  <span
                    className="worker-backend-icon"
                    data-kind={kind}
                    data-process={isProcess ? "true" : undefined}
                    aria-hidden="true"
                  >
                    <HarnessGlyph kind={kind} />
                  </span>
                  <span className="worker-backend-name">{EXECUTOR_KIND_LABELS[kind]}</span>
                  {isDefault ? (
                    <span className="worker-backend-badge" data-tone="default">
                      Default
                    </span>
                  ) : null}
                  {isProcess ? (
                    <span className="worker-backend-badge" data-tone="muted">
                      Process
                    </span>
                  ) : (
                    <span
                      className="worker-section-note mono"
                      title="Advisory models reported by this Worker for this Harness"
                    >
                      {models.length === 0 ? "Model: Harness default" : `Models: ${models.join(", ")}`}
                    </span>
                  )}
                </li>
              );
            })}
          </ul>
        )}
      </section>

      {/* E. Capabilities & Roles */}
      <section className="worker-drawer-section" aria-label="Capabilities and roles">
        <header className="worker-section-head">
          <span className="worker-section-title">Capabilities &amp; Roles</span>
          {capabilities.length > 0 ? (
            <span className="worker-section-note tabular">{capabilities.length}</span>
          ) : null}
        </header>

        {capabilities.length > 0 ? (
          <ul className="worker-capability-chips" aria-label="Reported capabilities">
            {capabilities.map((label) => {
              const unknown = isUnknownCapability(label, worker.unknownCapabilities);
              return (
                <li
                  key={label}
                  className="capability-chip"
                  data-unknown={unknown ? "true" : undefined}
                  title={
                    unknown
                      ? "Not registered in the Hub capability catalog; Tasks requiring this capability will not match this Worker."
                      : undefined
                  }
                >
                  {label}
                  {unknown ? <span className="capability-flag">unknown</span> : null}
                </li>
              );
            })}
          </ul>
        ) : (
          <p className="worker-section-empty">No capabilities reported.</p>
        )}

        {worker.roles.length > 0 ? (
          <div className="worker-roles-row">
            <span className="worker-subsection-label">Roles</span>
            <ul className="worker-capability-chips" aria-label="Worker roles">
              {worker.roles.map((role) => (
                <li key={role} className="capability-chip">
                  {role}
                </li>
              ))}
            </ul>
          </div>
        ) : null}
      </section>

      {/* F. Enrollment & Access */}
      <section className="worker-drawer-section worker-drawer-admin" aria-label="Enrollment and access">
        <header className="worker-section-head">
          <span className="worker-section-title">Enrollment &amp; Access</span>
        </header>
        <dl className="worker-admin-list">
          <dt>Approval</dt>
          <dd>{APPROVAL_LABELS[worker.approval]}</dd>
          <dt>Enrollment</dt>
          <dd data-worker-detail="enrolled">
            {detailStatus === "loading" ? (
              "Loading…"
            ) : detailStatus !== "ready" || detail?.createdAtMs == null ? (
              "Unavailable"
            ) : (
              <span title={`Enrolled ${formatTimestamp(detail.createdAtMs)}`}>
                {formatRelativeTime(detail.createdAtMs)}
              </span>
            )}
          </dd>
          {detail?.rotatedAtMs != null ? (
            <>
              <dt>Credential rotated</dt>
              <dd>
                <span title={`Rotated ${formatTimestamp(detail.rotatedAtMs)}`}>
                  {formatRelativeTime(detail.rotatedAtMs)}
                </span>
              </dd>
            </>
          ) : null}
        </dl>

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
    </>
  );
}
