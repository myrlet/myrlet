/**
 * Lazily read the Admin-only Worker detail view once per mounted card.
 *
 * The Global Snapshot intentionally omits credential lifecycle timestamps and
 * claimable Task IDs, so opening Details is the first point that needs the
 * dedicated `GET /v1/workers/{id}` read. A failed read stays local to the card
 * and can be retried without affecting the Snapshot-backed summary.
 */

import { useCallback, useEffect, useRef, useState } from "react";

import type { WorkerDetail } from "../../api/types";
import { describeHubError } from "../../api/errors";

export type WorkerDetailStatus = "idle" | "loading" | "ready" | "unavailable";

export interface WorkerDetailState {
  readonly detail: WorkerDetail | null;
  readonly status: WorkerDetailStatus;
  readonly error: string | null;
  readonly loadOnce: () => Promise<void>;
  readonly retry: () => Promise<void>;
}

export function useWorkerDetail(
  workerId: string,
  fetchWorkerDetail: (workerId: string) => Promise<WorkerDetail>,
): WorkerDetailState {
  const [detail, setDetail] = useState<WorkerDetail | null>(null);
  const [status, setStatus] = useState<WorkerDetailStatus>("idle");
  const [error, setError] = useState<string | null>(null);
  const requestedRef = useRef(false);
  const requestRef = useRef(0);

  useEffect(() => {
    requestedRef.current = false;
    requestRef.current += 1;
    setDetail(null);
    setStatus("idle");
    setError(null);
    return () => {
      requestRef.current += 1;
    };
  }, [workerId]);

  const load = useCallback(async (): Promise<void> => {
    const request = ++requestRef.current;
    setStatus("loading");
    setError(null);
    try {
      const next = await fetchWorkerDetail(workerId);
      if (request === requestRef.current) {
        setDetail(next);
        setStatus("ready");
      }
    } catch (loadError) {
      if (request === requestRef.current) {
        setStatus("unavailable");
        setError(describeHubError(loadError));
      }
    }
  }, [fetchWorkerDetail, workerId]);

  const loadOnce = useCallback(async (): Promise<void> => {
    if (requestedRef.current) {
      return;
    }
    requestedRef.current = true;
    await load();
  }, [load]);

  const retry = useCallback(async (): Promise<void> => {
    requestedRef.current = true;
    await load();
  }, [load]);

  return { detail, status, error, loadOnce, retry };
}
