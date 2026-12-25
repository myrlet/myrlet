import { ArrowLeft } from "lucide-react";
import { DialogClose } from "../shared/ui/Dialog";
import { useState } from "react";
import type { RefObject } from "react";

import { useSpaceGrants } from "../state/useAccessFacts";
import type { WorkspaceHub } from "../state/workspaceHub";
import type { TaskSpaceSummary } from "../model/taskSpaces";
import { WorkbenchShell } from "./WorkbenchShell";
import type { CreateEnrollmentCodeRequest, CreateEnrollmentCodeResponse, SpaceAccessLevel } from "../api/types";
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
  | "refreshRevision"
  | "workerRevision"
  | "onSelectTask"
  | "onFocusWorker"
  | "onCopyText"
>;

export interface WorkersWorkbenchProps extends WorkersSurfaceProps {
  readonly fromTask?: boolean;
  readonly spaces?: readonly TaskSpaceSummary[];
  readonly initialSpace?: string | null;
  readonly accessSession?: Pick<WorkspaceHub, "clientRef" | "spaceRevision" | "failSession">;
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
  const [inspected, setInspected] = useState(props.initialSpace);
  const spaces = props.spaces ?? [];
  // General is implicit. With a single other Space, show its explicit grant alongside it.
  const general = spaces.find(item => item.id === "general");
  const onlyOther = general && spaces.length === 2 ? spaces.find(item => item !== general) : undefined;
  const space = spaces.find(item => item.id === inspected) ?? onlyOther ?? general ?? spaces[0];
  const grants = useSpaceGrants(props.accessSession, space?.id, props.accessSession?.spaceRevision ?? 0);
  const onSetGrant = canManage && props.accessSession
    ? async (spaceId: string, workerId: string, level: SpaceAccessLevel | null): Promise<void> => {
        const client = props.accessSession?.clientRef.current;
        if (!client) return;
        if (level === null) {
          await client.deleteSpaceGrant(spaceId, workerId);
        } else {
          await client.putSpaceGrant(spaceId, workerId, { level });
        }
        grants.retry();
      }
    : undefined;
  const access = space && { spaces, space, grants, onChange: setInspected, onSetGrant };
  return (
    <WorkbenchShell
      label="Workers and pairing"
      onClose={onClose}
      fallbackRef={returnFocusRef}
      header={
        <div className="bench-nav fleet-nav flex items-center gap-2 text-muted">
          {pairingOpen ? (
            <>
              <button type="button" onClick={() => setPairingOpen(false)}>
                <ArrowLeft size={15} />Workers
              </button>
              <span>Pair a Worker</span>
            </>
          ) : (
            <>
              <DialogClose aria-label={props.fromTask ? "Back to task" : "Back to canvas"}>
                <ArrowLeft size={15} />{props.fromTask ? "Task" : "Canvas"}
              </DialogClose>
              <span>Workers</span>
            </>
          )}
        </div>
      }
    >
      <div style={pairingOpen ? { display: "none" } : { display: "contents" }}>
        <WorkersView {...props} access={access} onOpenPairing={() => setPairingOpen(true)} />
      </div>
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
