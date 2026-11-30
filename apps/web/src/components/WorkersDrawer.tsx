/**
 * Workers & Pairing drawer.
 *
 * At `≥1025px` it docks as a persistent column beside the live workspace; below
 * that it slides over the still-mounted workspace behind a backdrop. Escape closes
 * it through the workspace keyboard priority, the backdrop and its own button close
 * it too, and focus returns to the real opener (the App Bar pill as fallback). The
 * drawer owns its header, refresh, and the pairing dialog; the workspace supplies
 * the session facts and Worker commands.
 */

import { useState } from "react";
import type { RefObject } from "react";
import { Plus, RefreshCw, X } from "lucide-react";

import { useModalFocus } from "../state/useModalFocus";
import type {
  CreateEnrollmentCodeRequest,
  CreateEnrollmentCodeResponse,
} from "../api/types";
import { PairingCard } from "./workers/PairingCard";
import { WorkersView } from "./WorkersView";
import type { WorkersViewProps } from "./WorkersView";
import { workerCounts } from "./workers/workerFilters";

type WorkersSurfaceProps = Pick<
  WorkersViewProps,
  | "workers"
  | "tasks"
  | "canManage"
  | "onApproveWorker"
  | "onRotateWorker"
  | "onRevokeWorker"
  | "onUpdateWorker"
  | "onFetchWorkerDetail"
  | "onSelectTask"
  | "onFocusWorker"
  | "focusWorkerId"
  | "onOpenPairing"
  | "onCopyText"
>;

export interface WorkersDrawerProps extends WorkersSurfaceProps {
  readonly baseUrl: string;
  readonly issued: CreateEnrollmentCodeResponse | null;
  readonly busy: boolean;
  readonly onCreateEnrollmentCode: (
    request: CreateEnrollmentCodeRequest,
  ) => Promise<void>;
  readonly docked?: boolean;
  readonly onRefresh: () => Promise<void>;
  readonly onClose: () => void;
  /** Fallback for close focus: the App Bar pill, used when the real opener is gone. */
  readonly returnFocusRef: RefObject<HTMLElement | null>;
}

export function WorkersDrawer(props: WorkersDrawerProps) {
  const {
    docked = false,
    canManage,
    baseUrl,
    workers,
    tasks,
    issued,
    busy,
    onRefresh,
    onClose,
    onCreateEnrollmentCode,
    onApproveWorker,
    onRotateWorker,
    onRevokeWorker,
    onUpdateWorker,
    onFetchWorkerDetail,
    onSelectTask,
    onFocusWorker,
    focusWorkerId,
    onCopyText,
    returnFocusRef,
  } = props;

  const [pairingOpen, setPairingOpen] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const { panelRef, onKeyDown } = useModalFocus({
    open: true,
    trapTab: !docked,
    fallbackRef: returnFocusRef,
  });

  const { online, offline, pending, revoked } = workerCounts(workers);
  const openPairing = (): void => setPairingOpen(true);

  const panel = (
    <aside
      ref={panelRef}
      className="workers-drawer-panel"
      data-docked={docked}
      role={docked ? "complementary" : "dialog"}
      aria-modal={docked ? undefined : true}
      aria-label="Workers and pairing"
      tabIndex={-1}
      onKeyDown={onKeyDown}
    >
      <header className="workers-drawer-header">
        <div className="workers-drawer-heading">
          <h2 className="workers-drawer-title">Workers</h2>
          {workers.length > 0 && (
            <ul className="worker-fleet-counts" aria-label="Worker status totals">
              <li data-tone="online">{online} Online</li>
              {offline > 0 && <li data-tone="offline">{offline} Offline</li>}
              {pending > 0 && <li data-tone="pending">{pending} Awaiting approval</li>}
              {revoked > 0 && <li data-tone="revoked">{revoked} Revoked</li>}
            </ul>
          )}
        </div>
        {canManage && (
          <button
            type="button"
            className="button button-sm button-primary worker-pair-trigger"
            aria-haspopup="dialog"
            aria-expanded={pairingOpen}
            aria-controls="worker-pairing"
            onClick={() => setPairingOpen((open) => !open)}
          >
            <Plus size={13} aria-hidden="true" /> Pair worker
          </button>
        )}
        <button
          type="button"
          className="icon-button worker-refresh"
          aria-label={refreshing ? "Refreshing Workers" : "Refresh Workers"}
          title={refreshing ? "Refreshing Workers" : "Refresh Workers"}
          aria-busy={refreshing}
          disabled={refreshing}
          onClick={async () => {
            setRefreshing(true);
            try {
              await onRefresh();
            } finally {
              setRefreshing(false);
            }
          }}
        >
          <RefreshCw size={14} aria-hidden="true" />
        </button>
        <button
          type="button"
          className="icon-button"
          aria-label="Close workers drawer"
          onClick={onClose}
        >
          <X size={15} aria-hidden="true" />
        </button>
      </header>
      {canManage && pairingOpen && (
        <PairingCard
          baseUrl={baseUrl}
          issued={issued}
          busy={busy}
          onCreateEnrollmentCode={onCreateEnrollmentCode}
          onCopyText={onCopyText}
          onClose={() => setPairingOpen(false)}
        />
      )}
      <div className="workers-drawer-body">
        <WorkersView
          canManage={canManage}
          workers={workers}
          tasks={tasks}
          onApproveWorker={onApproveWorker}
          onRotateWorker={onRotateWorker}
          onRevokeWorker={onRevokeWorker}
          onUpdateWorker={onUpdateWorker}
          onFetchWorkerDetail={onFetchWorkerDetail}
          onSelectTask={onSelectTask}
          onFocusWorker={onFocusWorker}
          focusWorkerId={focusWorkerId}
          onOpenPairing={openPairing}
          onCopyText={onCopyText}
        />
      </div>
    </aside>
  );

  return docked ? (
    panel
  ) : (
    <div
      className="workers-drawer-backdrop"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      {panel}
    </div>
  );
}
