import { useState } from "react";
import type { ReactNode, RefObject } from "react";

import { WorkbenchShell } from "./WorkbenchShell";
import type { CreateEnrollmentCodeRequest, CreateEnrollmentCodeResponse } from "../api/types";
import { PairingCard } from "./workers/PairingCard";
import { WorkersView } from "./WorkersView";
import type { WorkersViewProps } from "./WorkersView";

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
  | "onFetchWorkerMetricsHistory"
  | "refreshRevision"
  | "workerRevision"
  | "onSelectTask"
  | "onFocusWorker"
  | "onCopyText"
>;

export interface WorkersWorkbenchProps extends WorkersSurfaceProps {
  readonly children?: ReactNode;
  readonly baseUrl: string;
  readonly issued: CreateEnrollmentCodeResponse | null;
  readonly busy: boolean;
  readonly onCreateEnrollmentCode: (request: CreateEnrollmentCodeRequest) => Promise<void>;
  readonly onClose: () => void;
  /** Fallback for close focus: the App Bar pill, used when the real opener is gone. */
  readonly returnFocusRef: RefObject<HTMLElement | null>;
}

export function WorkersWorkbench(props: WorkersWorkbenchProps) {
  const { baseUrl, issued, busy, onCreateEnrollmentCode, onCopyText, onClose, canManage, returnFocusRef } = props;
  const [pairingOpen, setPairingOpen] = useState(false);
  return (
    <WorkbenchShell
      label="Workers and pairing"
      onClose={onClose}
      fallbackRef={returnFocusRef}
      header={
        <div className="bench-nav fleet-nav flex items-center gap-2 text-muted">
          <button type="button" onClick={onClose}>
            ← Canvas
          </button>
          <span>Workers</span>
        </div>
      }
    >
      <WorkersView {...props} onOpenPairing={() => setPairingOpen(true)} />
      {props.children}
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
    </WorkbenchShell>
  );
}
