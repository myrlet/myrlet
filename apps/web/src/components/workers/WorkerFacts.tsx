import { Button } from "../../shared/ui/Button";
import { ModelGlyph } from "./ModelGlyph";
import type { WorkerApprovalStatus, WorkerDetail, WorkerRecord } from "../../api/types";
import { EXECUTOR_KIND_LABELS, formatRelativeTime, formatTimestamp, isUnknownCapability } from "../../format";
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

export function WorkerFacts({ worker }: Pick<WorkerFactsProps, "worker">) {
  const executors = workerExecutors(worker);
  const capabilities = [...new Set([...workerCapabilities(worker), ...worker.unknownCapabilities])].sort();

  return (
    <>
      {/* D. Execution Backends & Models */}
      <section className="runtime-part" aria-label="Execution backends">
        <header className="worker-section-head">
          <span className="worker-section-title">Execution backends</span>
          {executors.length > 0 ? <span className="worker-section-note tabular">{executors.length}</span> : null}
        </header>
        {executors.length === 0 ? (
          <p className="worker-section-empty">Not reported</p>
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
                  {!isProcess && (
                    <span
                      className="worker-section-note mono backend-models"
                      title="Advisory models reported by this Worker for this Harness"
                    >
                      {models.length === 0 ? "Harness default" : models.map((model, i) => (
                        <span key={i} className="backend-model">
                          <ModelGlyph model={model} />{model}
                        </span>
                      ))}
                    </span>
                  )}
                </li>
              );
            })}
          </ul>
        )}
      </section>

      {/* E. Capabilities */}
      <section className="runtime-part" aria-label="Capabilities">
        <header className="worker-section-head">
          <span className="worker-section-title">Capabilities</span>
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
      </section>
    </>
  );
}

export function Enrollment({ worker, detail, detailStatus, detailError, onRetryDetail }: WorkerFactsProps) {
  return (
    <div className="fleet-enrollment text-xs text-muted" aria-label="Enrollment and access">
      {APPROVAL_LABELS[worker.approval]} · Enrolled{" "}
      <span
        data-worker-detail="enrolled"
        title={detail?.createdAtMs == null ? undefined : formatTimestamp(detail.createdAtMs)}
      >
        {detailStatus === "loading"
          ? "Loading…"
          : detailStatus !== "ready" || detail?.createdAtMs == null
            ? "Unavailable"
            : formatRelativeTime(detail.createdAtMs)}
      </span>
      {detail?.rotatedAtMs != null && (
        <span title={formatTimestamp(detail.rotatedAtMs)}>
          {" "}
          · Credential rotated {formatRelativeTime(detail.rotatedAtMs)}
        </span>
      )}
      {detailStatus === "unavailable" ? (
        <div className="alert alert-error" role="alert">
          <span>
            Worker details unavailable
            {detailError ? `: ${detailError}` : "."}
          </span>
          <Button size="sm" onClick={onRetryDetail}>
            Retry
          </Button>
        </div>
      ) : null}
    </div>
  );
}
