import { useMemo, useState } from "react";

import type {
  CreateEnrollmentCodeRequest,
  CreateEnrollmentCodeResponse,
  PermissionTier,
  RotateWorkerResponse,
  WorkerDetail,
  WorkerRecord,
} from "../api/types";
import { PairingCard } from "./workers/PairingCard";
import { WorkerCard } from "./workers/WorkerCard";
import {
  WORKER_FILTERS,
  workerMatchesQuery,
  workerState,
} from "./workers/workerFilters";
import type { WorkerFilter } from "./workers/workerFilters";

export interface WorkersViewProps {
  readonly baseUrl: string;
  readonly workers: readonly WorkerRecord[];
  /** Read one Worker's detail; revision and report come from that single response. */
  readonly fetchWorkerDetail: (workerId: string) => Promise<WorkerDetail>;
  /** Bumped by an explicit Refresh so each card reloads its displayed Detail. */
  readonly refreshTick: number;
  readonly issued: CreateEnrollmentCodeResponse | null;
  readonly busy: boolean;
  readonly pairingOpen: boolean;
  readonly canManage: boolean;
  readonly onCreateEnrollmentCode: (
    request: CreateEnrollmentCodeRequest,
  ) => Promise<void>;
  readonly onApproveWorker: (workerId: string) => Promise<void>;
  readonly onApplyWorkerConfig: (workerId: string, revision: number) => Promise<void>;
  readonly onRotateWorker: (workerId: string) => Promise<RotateWorkerResponse>;
  readonly onRevokeWorker: (workerId: string) => Promise<void>;
  readonly onUpdateWorkerPermissionTier?: (workerId: string, tier: PermissionTier) => Promise<void>;
  readonly onCopyText: (label: string, text: string) => void;
}

export function WorkersView(props: WorkersViewProps) {
  const {
    baseUrl,
    workers,
    fetchWorkerDetail,
    refreshTick,
    onCreateEnrollmentCode,
    onApproveWorker,
    onApplyWorkerConfig,
    onRotateWorker,
    onRevokeWorker,
    onUpdateWorkerPermissionTier,
    onCopyText,
  } = props;

  const [filter, setFilter] = useState<WorkerFilter>("all");
  const [query, setQuery] = useState("");
  const trimmedQuery = query.trim().toLowerCase();

  const filtering = workers.length > 5;
  const visible = useMemo(
    () =>
      filtering ? workers.filter(
        (worker) =>
          (filter === "all" || workerState(worker) === filter) &&
          workerMatchesQuery(worker, trimmedQuery),
      ) : workers,
    [filtering, workers, filter, trimmedQuery],
  );

  return (
    <section className="workers-view" aria-label="Workers and pairing">
      <div className="workers-scroll">
        <div id="worker-pairing" hidden={!props.pairingOpen}>
          {props.pairingOpen ? (
            <PairingCard
              issued={props.issued}
              busy={props.busy}
              baseUrl={baseUrl}
              onCreateEnrollmentCode={onCreateEnrollmentCode}
              onCopyText={onCopyText}
            />
          ) : null}
        </div>

        {filtering ? (
          <div className="workers-toolbar">
            <div className="filter-pills" role="group" aria-label="Filter Workers by status">
              {WORKER_FILTERS.map((option) => (
                <button
                  key={option.value}
                  type="button"
                  className="filter-pill"
                  data-active={filter === option.value}
                  aria-pressed={filter === option.value}
                  onClick={() => setFilter(option.value)}
                >
                  {option.label}
                </button>
              ))}
            </div>
            <input
              className="input view-search"
              type="search"
              aria-label="Search workers"
              placeholder="Search workers…"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
            />
          </div>
        ) : null}

        {workers.length === 0 ? (
          <div className="pane-empty">
            <span className="pane-empty-title">No Workers enrolled</span>
            {props.canManage && <span>Pair a host, then start its Worker daemon.</span>}
          </div>
        ) : visible.length === 0 ? (
          <div className="pane-empty">
            <span className="pane-empty-title">No matching Workers</span>
            <span>No Worker matches the current status filter or search.</span>
            <button
              type="button"
              className="button button-sm"
              onClick={() => {
                setFilter("all");
                setQuery("");
              }}
            >
              Clear filters
            </button>
          </div>
        ) : (
          <div className="worker-equipment-list">
            {visible.map((worker) => (
              <WorkerCard
                key={worker.workerId}
                worker={worker}
                canManage={props.canManage}
                fetchWorkerDetail={fetchWorkerDetail}
                refreshTick={refreshTick}
                onApproveWorker={onApproveWorker}
                onApplyWorkerConfig={onApplyWorkerConfig}
                onRotateWorker={onRotateWorker}
                onRevokeWorker={onRevokeWorker}
                onUpdateWorkerPermissionTier={onUpdateWorkerPermissionTier}
                onCopyText={onCopyText}
              />
            ))}
          </div>
        )}
      </div>
    </section>
  );
}
