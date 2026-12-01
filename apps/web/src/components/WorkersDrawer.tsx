/**
 * Workers & Pairing — a centered master–detail overlay.
 *
 * It is always a modal overlay: the workspace stays mounted and dimmed behind a
 * blurred backdrop, so nothing is docked beside it. Escape, the backdrop press,
 * and the header `×` all close it; the panel traps Tab and returns focus to the
 * real opener (the App Bar pill as fallback). The drawer owns pairing; the
 * workspace supplies the session facts and Worker commands.
 */

import { useState } from "react";
import type { RefObject } from "react";

import { useModalFocus } from "../state/useModalFocus";
import type {
  CreateEnrollmentCodeRequest,
  CreateEnrollmentCodeResponse,
} from "../api/types";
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
  /** Ignored: the panel is always an overlay. Kept for caller compatibility. */
  readonly docked?: boolean;
  readonly onRefresh?: () => Promise<void>;
  readonly onClose: () => void;
  /** Fallback for close focus: the App Bar pill, used when the real opener is gone. */
  readonly returnFocusRef: RefObject<HTMLElement | null>;
}

export function WorkersDrawer(props: WorkersDrawerProps) {
  const {
    canManage,
    baseUrl,
    workers,
    tasks,
    issued,
    busy,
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
    docked = false,
  } = props;

  const [pairingOpen, setPairingOpen] = useState(false);
  const { panelRef, onKeyDown } = useModalFocus({
    open: true,
    trapTab: true,
    fallbackRef: returnFocusRef,
  });

  const openPairing = (): void => setPairingOpen(true);

  if (docked) {
    return (
      <aside
        ref={panelRef}
        className="workers-panel workers-workspace"
        aria-label="Workers workspace"
        tabIndex={-1}
        onKeyDown={onKeyDown}
      >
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
          onClose={onClose}
        />
        {canManage && pairingOpen ? (
          <PairingCard
            baseUrl={baseUrl}
            issued={issued}
            busy={busy}
            onCreateEnrollmentCode={onCreateEnrollmentCode}
            onCopyText={onCopyText}
            onClose={() => setPairingOpen(false)}
          />
        ) : null}
      </aside>
    );
  }

  return (
    <div
      className="workers-backdrop"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <aside
        ref={panelRef}
        className="workers-panel"
        role="dialog"
        aria-modal="true"
        aria-label="Workers and pairing"
        tabIndex={-1}
        onKeyDown={onKeyDown}
      >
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
          onClose={onClose}
        />
        {canManage && pairingOpen ? (
          <PairingCard
            baseUrl={baseUrl}
            issued={issued}
            busy={busy}
            onCreateEnrollmentCode={onCreateEnrollmentCode}
            onCopyText={onCopyText}
            onClose={() => setPairingOpen(false)}
          />
        ) : null}
      </aside>
    </div>
  );
}
