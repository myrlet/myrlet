/**
 * Bounded history loader for one Worker's resource metrics (`GET /v1/workers/{id}/metrics/history`).
 *
 * - Preserves last-known samples while refreshing a window (`DESIGN.md`: operator owns viewport).
 * - Appends new samples incrementally via `afterSeq` when `latestSampleSeq` advances.
 * - Caps client paging at 3 pages (600 samples) and reports `truncated: true` honestly when
 *   more samples remain in the selected range.
 */

import { useCallback, useEffect, useRef, useState } from "react";

import { isAbortError } from "../../api/http";
import type {
  WorkerMetricSampleRecord,
  WorkerMetricsHistoryQuery,
  WorkerMetricsHistoryResponse,
} from "../../api/types";

export type MetricsWindowKey = "15m" | "1h" | "6h" | "24h";

export const METRICS_WINDOWS: readonly {
  readonly key: MetricsWindowKey;
  readonly label: string;
  readonly durationMs: number;
}[] = [
  { key: "15m", label: "15m", durationMs: 15 * 60_000 },
  { key: "1h", label: "1h", durationMs: 60 * 60_000 },
  { key: "6h", label: "6h", durationMs: 6 * 60 * 60_000 },
  { key: "24h", label: "24h", durationMs: 24 * 60 * 60_000 },
];

const PAGE_LIMIT = 200;
const MAX_PAGES = 3;

export type FetchWorkerMetricsHistory = (
  workerId: string,
  query?: WorkerMetricsHistoryQuery,
  signal?: AbortSignal,
) => Promise<WorkerMetricsHistoryResponse>;

export interface WorkerMetricsHistoryState {
  readonly windowKey: MetricsWindowKey;
  readonly setWindowKey: (next: MetricsWindowKey) => void;
  readonly samples: readonly WorkerMetricSampleRecord[];
  readonly loading: boolean;
  readonly error: string | null;
  readonly truncated: boolean;
  readonly retry: () => void;
}

function durationForWindow(key: MetricsWindowKey): number {
  return METRICS_WINDOWS.find((item) => item.key === key)?.durationMs ?? 60 * 60_000;
}

function mergeSamplesBySeq(
  existing: readonly WorkerMetricSampleRecord[],
  incoming: readonly WorkerMetricSampleRecord[],
  minSampledAtMs: number,
): WorkerMetricSampleRecord[] {
  const bySeq = new Map<number, WorkerMetricSampleRecord>();
  for (const sample of existing) {
    if (sample.sampledAtMs >= minSampledAtMs) {
      bySeq.set(sample.sampleSeq, sample);
    }
  }
  for (const sample of incoming) {
    if (sample.sampledAtMs >= minSampledAtMs) {
      bySeq.set(sample.sampleSeq, sample);
    }
  }
  return [...bySeq.values()].sort((a, b) => a.sampleSeq - b.sampleSeq);
}

export function useWorkerMetricsHistory(
  workerId: string,
  latestSampleSeq: number | null,
  fetcher?: FetchWorkerMetricsHistory,
): WorkerMetricsHistoryState {
  const [windowKey, setWindowKey] = useState<MetricsWindowKey>("1h");
  const [samples, setSamples] = useState<WorkerMetricSampleRecord[]>([]);
  const [loading, setLoading] = useState(Boolean(fetcher));
  const [resolvedWindow, setResolvedWindow] = useState<string | null>(null);
  const requestKey = `${workerId}/${windowKey}`;
  const [error, setError] = useState<string | null>(null);
  const [truncated, setTruncated] = useState(false);
  const [reloadNonce, setReloadNonce] = useState(0);

  const lastSeqRef = useRef<number | null>(null);
  const workerIdRef = useRef<string>(workerId);

  /* Reset history when switching to a different Worker. */
  useEffect(() => {
    if (workerIdRef.current !== workerId) {
      workerIdRef.current = workerId;
      lastSeqRef.current = null;
      setSamples([]);
      setError(null);
      setTruncated(false);
    }
  }, [workerId]);

  /* Full window load on Worker change, window change, or explicit Retry. */
  useEffect(() => {
    if (!fetcher) return;
    const controller = new AbortController();
    let cancelled = false;

    const loadWindow = async (): Promise<void> => {
      lastSeqRef.current = null;
      setLoading(true);
      setError(null);
      const toMs = Date.now();
      const fromMs = Math.max(0, toMs - durationForWindow(windowKey));

      try {
        const collected: WorkerMetricSampleRecord[] = [];
        let afterSeq: number | undefined;
        let hasMore = false;

        for (let page = 0; page < MAX_PAGES; page += 1) {
          const response = await fetcher(
            workerId,
            { fromMs, toMs, afterSeq, limit: PAGE_LIMIT },
            controller.signal,
          );
          if (cancelled) return;
          collected.push(...response.samples);
          if (response.nextAfterSeq === null) {
            hasMore = false;
            break;
          }
          afterSeq = response.nextAfterSeq;
          hasMore = true;
        }

        if (cancelled) return;
        const merged = mergeSamplesBySeq([], collected, fromMs);
        lastSeqRef.current =
          merged.length > 0 ? merged[merged.length - 1]!.sampleSeq : null;
        setSamples(merged);
        setTruncated(hasMore);
      } catch (loadError) {
        if (cancelled || isAbortError(loadError)) return;
        setSamples([]); setTruncated(false);
        setError(
          loadError instanceof Error
            ? loadError.message
            : "Could not load resource history",
        );
      } finally {
        if (!cancelled) { setResolvedWindow(requestKey); setLoading(false); }
      }
    };

    void loadWindow();
    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [fetcher, workerId, windowKey, reloadNonce, requestKey]);

  /* Incremental append when a newer sample arrives on the live Snapshot. */
  useEffect(() => {
    if (!fetcher || latestSampleSeq === null) return;
    const currentLast = lastSeqRef.current;
    if (currentLast === null || latestSampleSeq <= currentLast) return;

    const controller = new AbortController();
    let cancelled = false;
    const toMs = Date.now();
    const fromMs = Math.max(0, toMs - durationForWindow(windowKey));

    void fetcher(
      workerId,
      {
        fromMs,
        toMs,
        afterSeq: currentLast ?? undefined,
        limit: PAGE_LIMIT,
      },
      controller.signal,
    )
      .then((response) => {
        if (cancelled || response.samples.length === 0) return;
        setSamples((previous) => {
          const merged = mergeSamplesBySeq(previous, response.samples, fromMs);
          lastSeqRef.current =
            merged.length > 0 ? merged[merged.length - 1]!.sampleSeq : lastSeqRef.current;
          return merged;
        });
        if (response.nextAfterSeq !== null) {
          setTruncated(true);
        }
      })
      .catch((appendError) => {
        if (cancelled || isAbortError(appendError)) return;
        /* Keep existing history visible; transient append failure does not wipe chart. */
      });

    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [fetcher, workerId, windowKey, latestSampleSeq]);

  const retry = useCallback(() => {
    setReloadNonce((n) => n + 1);
  }, []);

  return {
    windowKey,
    setWindowKey,
    samples: resolvedWindow === requestKey ? samples : [],
    loading: Boolean(fetcher) && (loading || resolvedWindow !== requestKey),
    error: resolvedWindow === requestKey ? error : null,
    truncated: resolvedWindow === requestKey && truncated,
    retry,
  };
}
