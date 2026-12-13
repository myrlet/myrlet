/**
 * Read the Admin-only Worker detail view for one mounted card.
 *
 * The Global Snapshot intentionally omits credential lifecycle timestamps and
 * claimable Task IDs, so opening Details is the first point that needs the
 * dedicated `GET /v1/workers/{id}` read. A failed read stays local to the card
 * and can be retried without affecting the Snapshot-backed summary.
 *
 * Once read, a change of `revision` (live stream open or reconnect, manual
 * refresh, visibility recovery, or a Worker change hint) reads it again in the
 * background, keeping the last detail visible. At most one read is in flight;
 * a revision change during a read runs it once more afterwards.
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
  revision: string | number = 0,
): WorkerDetailState {
  const [detail, setDetail] = useState<WorkerDetail | null>(null);
  const [status, setStatus] = useState<WorkerDetailStatus>("idle");
  const [error, setError] = useState<string | null>(null);
  const requestedRef = useRef(false);
  /** Bumped per Worker and on unmount; a read from an older generation is discarded. */
  const generationRef = useRef(0);
  const busyRef = useRef(false);
  const queuedRef = useRef(false);
  const fetchRef = useRef(fetchWorkerDetail);

  useEffect(() => {
    fetchRef.current = fetchWorkerDetail;
  }, [fetchWorkerDetail]);

  useEffect(() => {
    requestedRef.current = false;
    busyRef.current = false;
    queuedRef.current = false;
    generationRef.current += 1;
    setDetail(null);
    setStatus("idle");
    setError(null);
    return () => {
      generationRef.current += 1;
    };
  }, [workerId]);

  const load = useCallback(
    async (background: boolean): Promise<void> => {
      if (busyRef.current) {
        queuedRef.current = true;
        return;
      }
      const generation = generationRef.current;
      busyRef.current = true;
      let foreground = !background;
      do {
        queuedRef.current = false;
        if (foreground) {
          setStatus("loading");
          setError(null);
        }
        foreground = false;
        try {
          const next = await fetchRef.current(workerId);
          if (generation !== generationRef.current) return;
          setDetail(next);
          setStatus("ready");
          setError(null);
        } catch (loadError) {
          if (generation !== generationRef.current) return;
          setStatus("unavailable");
          setError(describeHubError(loadError));
        }
      } while (queuedRef.current);
      busyRef.current = false;
    },
    [workerId],
  );

  const loadOnce = useCallback(async (): Promise<void> => {
    if (requestedRef.current) {
      return;
    }
    requestedRef.current = true;
    await load(false);
  }, [load]);

  const retry = useCallback(async (): Promise<void> => {
    requestedRef.current = true;
    await load(false);
  }, [load]);

  const seenRevisionRef = useRef(revision);
  useEffect(() => {
    if (revision === seenRevisionRef.current) return;
    seenRevisionRef.current = revision;
    if (requestedRef.current) void load(true);
  }, [revision, load]);

  return { detail, status, error, loadOnce, retry };
}
