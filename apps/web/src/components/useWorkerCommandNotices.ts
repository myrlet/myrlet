/** Add confirmation notices only after the Hub accepts a Worker command. */
import { useCallback } from "react";
import type {
  RotateWorkerResponse,
  WorkerUpdateRequest,
  WorkerUpdateResponse,
} from "../api/types";

interface WorkerCommandSource {
  readonly rotateWorker: (workerId: string) => Promise<RotateWorkerResponse>;
  readonly revokeWorker: (workerId: string) => Promise<void>;
  readonly approveWorker: (workerId: string) => Promise<void>;
  readonly updateWorker: (
    workerId: string,
    request: WorkerUpdateRequest,
  ) => Promise<WorkerUpdateResponse>;
}

export function useWorkerCommandNotices(
  hub: WorkerCommandSource,
  notify: (message: string, tone?: "neutral" | "error") => void,
) {
  const rotateWorker = useCallback(
    async (workerId: string) => {
      const response = await hub.rotateWorker(workerId);
      notify("Credential rotated");
      return response;
    },
    [hub.rotateWorker, notify],
  );

  const revokeWorker = useCallback(
    async (workerId: string): Promise<void> => {
      await hub.revokeWorker(workerId);
      notify("Worker revoked");
    },
    [hub.revokeWorker, notify],
  );

  const approveWorker = useCallback(
    async (workerId: string): Promise<void> => {
      await hub.approveWorker(workerId);
      notify("Worker approved");
    },
    [hub.approveWorker, notify],
  );

  const updateWorker = useCallback(
    async (
      workerId: string,
      request: WorkerUpdateRequest,
    ): Promise<WorkerUpdateResponse> => {
      const stored = await hub.updateWorker(workerId, request);
      notify("Worker attributes saved");
      return stored;
    },
    [hub.updateWorker, notify],
  );

  return { rotateWorker, revokeWorker, approveWorker, updateWorker };
}
