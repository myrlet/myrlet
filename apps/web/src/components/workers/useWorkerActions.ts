/**
 * Local confirmation + request lifecycle for one enrolled Worker card.
 *
 * Rotate and Revoke are destructive, so each one arms an inline confirmation before any
 * Hub command runs. Attributes (permission tier, display name, roles) are an Admin
 * `PATCH /v1/workers/{id}`; the form owns its draft, this hook owns the in-flight flag and
 * the honest error. The card owns only presentation. A response that lands after unmount
 * is dropped.
 */

import { useCallback, useEffect, useRef, useState } from "react";

import type {
  RotateWorkerResponse,
  WorkerUpdateRequest,
  WorkerUpdateResponse,
} from "../../api/types";
import { describeHubError } from "../../api/errors";

export type PendingAction = "rotate" | "revoke" | null;

interface UseWorkerActionsOptions {
  readonly workerId: string;
  readonly onApproveWorker: (workerId: string) => Promise<void>;
  readonly onRotateWorker: (workerId: string) => Promise<RotateWorkerResponse>;
  readonly onRevokeWorker: (workerId: string) => Promise<void>;
  readonly onUpdateWorker: (
    workerId: string,
    request: WorkerUpdateRequest,
  ) => Promise<WorkerUpdateResponse>;
}

export function useWorkerActions({
  workerId,
  onApproveWorker,
  onRotateWorker,
  onRevokeWorker,
  onUpdateWorker,
}: UseWorkerActionsOptions) {
  const [pending, setPending] = useState<PendingAction>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [rotatedCredential, setRotatedCredential] = useState<string | null>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  /** Run one Hub command under the card's busy/error state. */
  const run = useCallback(
    async (operation: () => Promise<void>): Promise<boolean> => {
      setBusy(true);
      setError(null);
      try {
        await operation();
        return true;
      } catch (actionError) {
        if (mountedRef.current) {
          setError(describeHubError(actionError));
        }
        return false;
      } finally {
        if (mountedRef.current) {
          setBusy(false);
        }
      }
    },
    [],
  );

  /** Arm one confirmation and clear any previous failure wording. */
  const request = useCallback((action: Exclude<PendingAction, null>) => {
    setError(null);
    setPending(action);
  }, []);

  const cancel = useCallback(() => {
    setPending(null);
  }, []);

  const rotate = useCallback(async (): Promise<void> => {
    setBusy(true);
    setError(null);
    try {
      const response = await onRotateWorker(workerId);
      if (mountedRef.current) {
        setRotatedCredential(response.credential);
        setPending(null);
      }
    } catch (rotateError) {
      if (mountedRef.current) {
        setError(describeHubError(rotateError));
      }
    } finally {
      if (mountedRef.current) {
        setBusy(false);
      }
    }
  }, [onRotateWorker, workerId]);

  const revoke = useCallback(async (): Promise<void> => {
    setBusy(true);
    setError(null);
    try {
      await onRevokeWorker(workerId);
      if (mountedRef.current) {
        setPending(null);
        setRotatedCredential(null);
      }
    } catch (revokeError) {
      if (mountedRef.current) {
        setError(describeHubError(revokeError));
      }
    } finally {
      if (mountedRef.current) {
        setBusy(false);
      }
    }
  }, [onRevokeWorker, workerId]);

  const approve = useCallback(async (): Promise<void> => {
    await run(() => onApproveWorker(workerId));
  }, [onApproveWorker, run, workerId]);

  /** Persist Worker attributes; the Hub echoes only the stored fields. */
  const update = useCallback(
    async (request_: WorkerUpdateRequest): Promise<boolean> =>
      run(async () => {
        await onUpdateWorker(workerId, request_);
      }),
    [onUpdateWorker, run, workerId],
  );

  return {
    pending,
    busy,
    error,
    rotatedCredential,
    request,
    cancel,
    rotate,
    revoke,
    approve,
    update,
  };
}
