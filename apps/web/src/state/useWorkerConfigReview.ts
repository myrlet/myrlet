/**
 * The scheduling report one Administrator is reviewing for one Worker, plus the Worker's
 * current applied state.
 *
 * Two independent reads of `GET /v1/workers/{id}` serve two purposes:
 *
 * - `reviewed` is the immutable revision/content pair under review. It is set only by an
 *   explicit `load` (the "Review & apply" action), so an Admin always submits exactly the
 *   revision whose body they saw. It is never replaced by a background refresh; instead, an
 *   explicit `load` clears it while the read is in flight, and a failed read leaves it
 *   null. Apply is therefore unavailable from the moment an explicit reload starts until a
 *   successful read supplies both revision and body from the same response.
 * - `detail` is the Worker's current applied configuration, revisions, and Slots, for
 *   display. It is refreshed on mount, when the Snapshot's `configurationPending` flips,
 *   and on explicit Refresh, and never touches `reviewed`.
 *
 * Because `detail` refreshes independently, applied Slots stay correct even when automatic
 * Apply keeps `configurationPending` false. A `null` reported revision is the normal "no
 * inventory yet" state, not an error; a genuine request failure is reported as an error.
 * The Global Snapshot is a bounded, potentially stale read model and is not consulted for
 * the review pair; the Hub's atomic revision check guards every Apply.
 */

import { useCallback, useEffect, useRef, useState } from "react";

import type { WorkerDetail, WorkerSchedulingConfig } from "../api/types";

/** One reviewed report and the exact revision it was reported at, from one read. */
export interface ReviewedConfig {
  readonly revision: number;
  readonly config: WorkerSchedulingConfig;
}

/** One Worker's reviewed report plus the lifecycle of the read that fills it. */
export interface WorkerReview {
  /** The immutable revision/content pair under review; changed only by `load`/`clear`. */
  readonly reviewed: ReviewedConfig | null;
  /** The Worker's current Detail for display (applied Slots, revisions); independently refreshed. */
  readonly detail: WorkerDetail | null;
  readonly loading: boolean;
  readonly error: string | null;
  readonly detailError: string | null;
  /** Refresh the display Detail; never replaces the pair under review. */
  readonly refresh: () => Promise<void>;
  /** Load the report under review now, binding the body to the revision of that same read. */
  readonly load: () => Promise<ReviewedConfig | null>;
  /** Discard the reviewed pair (e.g. after a successful Apply). */
  readonly clear: () => void;
}

interface UseWorkerConfigReviewOptions {
  readonly workerId: string;
  /** Read one Worker's Detail; both the review pair and the display Detail come from it. */
  readonly fetchDetail: (workerId: string) => Promise<WorkerDetail>;
}

export function useWorkerConfigReview({
  workerId,
  fetchDetail,
}: UseWorkerConfigReviewOptions): WorkerReview {
  const [reviewed, setReviewed] = useState<ReviewedConfig | null>(null);
  const [detail, setDetail] = useState<WorkerDetail | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [detailError, setDetailError] = useState<string | null>(null);
  /** Bumped on every review load; a response whose token is stale is dropped. */
  const reviewTokenRef = useRef(0);
  /** Bumped on every display refresh so an older response cannot overwrite a newer one. */
  const refreshTokenRef = useRef(0);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  // Refresh the display Detail only: the applied Slots and revisions, not the review pair.
  const refresh = useCallback(async (): Promise<void> => {
    const token = ++refreshTokenRef.current;
    try {
      const next = await fetchDetail(workerId);
      if (mountedRef.current && refreshTokenRef.current === token) {
        setDetail(next);
        setDetailError(null);
      }
    } catch (refreshError) {
      if (mountedRef.current && refreshTokenRef.current === token) {
        setDetailError(
          refreshError instanceof Error
            ? refreshError.message
            : "The Worker detail could not be loaded.",
        );
      }
    }
  }, [fetchDetail, workerId]);

  // Load the report under review and freeze that revision/content pair.
  //
  // Clearing the previous pair first is what keeps Apply unavailable while the read is in
  // flight and after it fails: there is no older revision left to submit by mistake.
  const load = useCallback(async (): Promise<ReviewedConfig | null> => {
    const token = ++reviewTokenRef.current;
    const detailToken = ++refreshTokenRef.current;
    setReviewed(null);
    setLoading(true);
    setError(null);
    try {
      const next = await fetchDetail(workerId);
      if (!mountedRef.current || reviewTokenRef.current !== token) {
        return null; // an older response never replaces newer reviewed content
      }
      if (refreshTokenRef.current === detailToken) {
        setDetail(next);
        setDetailError(null);
      }
      const revision = next.reportedRevision;
      const config = next.reportedConfig;
      // No reported revision is the normal "no inventory yet" state, not an error.
      if (revision === null || config === null) {
        return null;
      }
      const pair: ReviewedConfig = { revision, config };
      setReviewed(pair);
      return pair;
    } catch (loadError) {
      if (!mountedRef.current || reviewTokenRef.current !== token) {
        return null;
      }
      setError(
        loadError instanceof Error
          ? loadError.message
          : "The report under review could not be loaded.",
      );
      return null;
    } finally {
      if (mountedRef.current && reviewTokenRef.current === token) {
        setLoading(false);
      }
    }
  }, [fetchDetail, workerId]);

  const clear = useCallback(() => {
    reviewTokenRef.current += 1;
    setReviewed(null);
    setLoading(false);
  }, []);

  return { reviewed, detail, loading, error, detailError, refresh, load, clear };
}
