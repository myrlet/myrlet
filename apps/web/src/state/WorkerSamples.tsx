import { createContext, useContext, useEffect, useState, type ReactNode } from "react";
import type { WorkerMetricSampleRecord, WorkerRecord } from "../api/types";
import { isWorkerOnline } from "../model/workerPresence";

type History = ReadonlyMap<string, readonly WorkerMetricSampleRecord[]>;
const Samples = createContext<History>(new Map());
export const useWorkerSamples = (id: string) => useContext(Samples).get(id) ?? [];

/** Snapshot has no history. Keep only distinct, ordered observations from this connection. */
export function collectSamples(previous: History, workers: readonly WorkerRecord[]): History {
  const next = new Map<string, readonly WorkerMetricSampleRecord[]>();
  for (const worker of workers) {
    const sample = worker.metrics?.latest;
    if (!sample || !isWorkerOnline(worker)) continue;
    const series = previous.get(worker.workerId) ?? [];
    const last = series.at(-1);
    if (!last || last.scope !== sample.scope || last.sampleSeq > sample.sampleSeq || last.sampledAtMs > sample.sampledAtMs) {
      next.set(worker.workerId, [sample]);
    } else if (last.sampleSeq === sample.sampleSeq || last.sampledAtMs === sample.sampledAtMs) {
      next.set(worker.workerId, series);
    } else {
      next.set(worker.workerId, [...series.slice(-35), sample]);
    }
  }
  return next.size === previous.size && [...next].every(([id, rows]) => previous.get(id) === rows) ? previous : next;
}

export function WorkerSamples({ workers, session, children }: {
  workers: readonly WorkerRecord[]; session: object | null; children: ReactNode;
}) {
  const [history, setHistory] = useState<History>(new Map());
  useEffect(() => setHistory(new Map()), [session]);
  useEffect(() => {
    if (session) setHistory(previous => collectSamples(previous, workers));
  }, [workers, session]);
  return <Samples.Provider value={history}>{children}</Samples.Provider>;
}
