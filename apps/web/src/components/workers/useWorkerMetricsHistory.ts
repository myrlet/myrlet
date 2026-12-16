/**
 * Bounded history loader for one Worker's resource metrics (`GET /v1/workers/{id}/metrics/history`).
 *
 * - Samples are best effort; history has gaps for periods a Worker did not report.
 * - Preserves last-known samples while refreshing a window (`DESIGN.md`: operator owns viewport).
 * - Appends new samples via `afterSeq` when the live Snapshot's `latestSampleSeq` advances.
 * - Reloads the window in the background when `refreshRevision` changes (stream open, reconnect,
 *   manual refresh, visibility recovery), even when `latestSampleSeq` did not change.
 * - Keeps at most one read in flight; triggers during a read run once more afterwards.
 * - The longest range holds about 8,640 ten-second samples. Bound pagination
 *   and report a partial window if the Hub still has more.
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

const PAGE_LIMIT = 1_000;
const MAX_PAGES = 9;

export type FetchWorkerMetricsHistory = (
  workerId: string,
  query?: WorkerMetricsHistoryQuery,
  signal?: AbortSignal,
) => Promise<WorkerMetricsHistoryResponse>;

export interface WorkerMetricsHistoryState {
  readonly windowKey: MetricsWindowKey;
  readonly setWindowKey: (next: MetricsWindowKey) => void;
  readonly samples: readonly WorkerMetricSampleRecord[];
  readonly window: readonly [number, number];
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

/** Foreground window load, background window reload, or incremental append. */
type HistoryRead = "window" | "reload" | "append";

async function readWindow(
  fetcher: FetchWorkerMetricsHistory,
  workerId: string,
  fromMs: number,
  toMs: number,
  signal: AbortSignal,
): Promise<{ samples: WorkerMetricSampleRecord[]; hasMore: boolean }> {
  const collected: WorkerMetricSampleRecord[] = [];
  let afterSeq: number | undefined;
  let hasMore = false;
  for (let page = 0; page < MAX_PAGES; page += 1) {
    const response = await fetcher(workerId, { fromMs, toMs, afterSeq, limit: PAGE_LIMIT }, signal);
    collected.push(...response.samples);
    /* A superseded read stops paging; the caller discards its result. */
    if (signal.aborted) break;
    if (response.nextAfterSeq === null) {
      hasMore = false;
      break;
    }
    afterSeq = response.nextAfterSeq;
    hasMore = true;
  }
  return { samples: mergeSamplesBySeq([], collected, fromMs), hasMore };
}

function lastSeqOf(samples: readonly WorkerMetricSampleRecord[]): number | null {
  return samples.length > 0 ? samples[samples.length - 1]!.sampleSeq : null;
}

export function useWorkerMetricsHistory(
  workerId: string,
  latestSampleSeq: number | null,
  fetcher?: FetchWorkerMetricsHistory,
  refreshRevision = 0,
): WorkerMetricsHistoryState {
  const [windowKey, setWindowKey] = useState<MetricsWindowKey>("1h");
  const [samples, setSamples] = useState<WorkerMetricSampleRecord[]>([]);
  const [window, setWindow] = useState<readonly [number, number]>([0, 0]);
  const [loading, setLoading] = useState(Boolean(fetcher));
  const [resolvedWindow, setResolvedWindow] = useState<string | null>(null);
  const requestKey = `${workerId}/${windowKey}`;
  const [error, setError] = useState<string | null>(null);
  const [truncated, setTruncated] = useState(false);
  const [reloadNonce, setReloadNonce] = useState(0);

  const lastSeqRef = useRef<number | null>(null);
  const latestRef = useRef(latestSampleSeq);
  /** Bumped by every foreground load and unmount; a read from an older generation is discarded. */
  const generationRef = useRef(0);
  const busyRef = useRef(false);
  const queuedRef = useRef<Exclude<HistoryRead, "window"> | null>(null);
  const controllerRef = useRef<AbortController | null>(null);

  useEffect(() => {
    latestRef.current = latestSampleSeq;
  }, [latestSampleSeq]);

  const read = useCallback(
    async (generation: number, first: HistoryRead): Promise<void> => {
      if (!fetcher) return;
      const key = `${workerId}/${windowKey}`;
      busyRef.current = true;
      let next: HistoryRead | null = first;
      while (next !== null && generation === generationRef.current) {
        const afterSeq = lastSeqRef.current;
        /* An append with nothing loaded yet reads the whole window instead. */
        const kind: HistoryRead = next === "append" && afterSeq === null ? "reload" : next;
        /* The sample that triggered an append may already have arrived with an earlier read. */
        const covered = kind === "append" && (latestRef.current ?? -Infinity) <= afterSeq!;
        const controller = new AbortController();
        controllerRef.current = controller;
        const toMs = Date.now();
        const fromMs = Math.max(0, toMs - durationForWindow(windowKey));
        try {
          if (kind === "append" && !covered) {
            const response = await fetcher(
              workerId,
              { fromMs, toMs, afterSeq: afterSeq!, limit: PAGE_LIMIT },
              controller.signal,
            );
            if (generation !== generationRef.current) return;
            if (response.samples.length > 0) {
              lastSeqRef.current = Math.max(afterSeq!, lastSeqOf(response.samples) ?? afterSeq!);
              setSamples((previous) => mergeSamplesBySeq(previous, response.samples, fromMs));
              setWindow([fromMs, toMs]);
            }
            if (response.nextAfterSeq !== null) setTruncated(true);
          } else if (kind !== "append") {
            const loaded = await readWindow(fetcher, workerId, fromMs, toMs, controller.signal);
            if (generation !== generationRef.current) return;
            lastSeqRef.current = lastSeqOf(loaded.samples);
            setSamples(loaded.samples);
            setWindow([fromMs, toMs]);
            setTruncated(loaded.hasMore);
            setError(null);
          }
        } catch (loadError) {
          if (generation !== generationRef.current) return;
          /* A failed append keeps the chart; the next sample hint reads again. A failed
             reload keeps last-known samples visible and states that the refresh failed. */
          if (!isAbortError(loadError) && kind !== "append") {
            if (kind === "window") {
              lastSeqRef.current = null;
              setSamples([]);
              setTruncated(false);
            }
            setError(loadError instanceof Error ? loadError.message : "Could not load resource history");
          }
        } finally {
          if (kind === "window" && generation === generationRef.current) {
            setResolvedWindow(key);
            setLoading(false);
          }
        }
        next = queuedRef.current;
        queuedRef.current = null;
      }
      if (generation === generationRef.current) busyRef.current = false;
    },
    [fetcher, workerId, windowKey],
  );

  /* Foreground load on Worker change, window change, or explicit Retry. */
  useEffect(() => {
    if (!fetcher) return;
    const generation = ++generationRef.current;
    controllerRef.current?.abort();
    queuedRef.current = null;
    lastSeqRef.current = null;
    setLoading(true);
    setError(null);
    void read(generation, "window");
    return () => {
      generationRef.current += 1;
      controllerRef.current?.abort();
      queuedRef.current = null;
      busyRef.current = false;
    };
  }, [fetcher, read, reloadNonce]);

  const request = useCallback(
    (kind: Exclude<HistoryRead, "window">) => {
      if (!fetcher) return;
      if (busyRef.current) {
        queuedRef.current = queuedRef.current === "reload" || kind === "reload" ? "reload" : "append";
        return;
      }
      void read(generationRef.current, kind);
    },
    [fetcher, read],
  );

  /* A newer sample on the live Snapshot: append it. */
  const seenLatestRef = useRef(latestSampleSeq);
  useEffect(() => {
    if (latestSampleSeq === seenLatestRef.current) return;
    seenLatestRef.current = latestSampleSeq;
    if (latestSampleSeq !== null) request("append");
  }, [latestSampleSeq, request]);

  /* The live stream (re)opened or the operator refreshed: samples may have arrived unseen. */
  const seenRevisionRef = useRef(refreshRevision);
  useEffect(() => {
    if (refreshRevision === seenRevisionRef.current) return;
    seenRevisionRef.current = refreshRevision;
    request("reload");
  }, [refreshRevision, request]);

  const retry = useCallback(() => {
    setReloadNonce((n) => n + 1);
  }, []);

  return {
    windowKey,
    setWindowKey,
    samples: resolvedWindow === requestKey ? samples : [],
    window,
    loading: Boolean(fetcher) && (loading || resolvedWindow !== requestKey),
    error: resolvedWindow === requestKey ? error : null,
    truncated: resolvedWindow === requestKey && truncated,
    retry,
  };
}
