import { createContext, useContext, useEffect, useMemo, useRef, useState } from "react";
import type { ReactNode } from "react";
import type { HubClient } from "../api/client";
import type { SnapshotTaskSummary, TaskRecord, WorkerRecord } from "../api/types";

/** Only fields omitted from the board snapshot that are needed on a card. */
export type TaskCardFacts = Pick<TaskRecord, "updatedAtMs" | "progress"> & Pick<TaskRecord["task"], "routing"> & { startedAtMs: number | null; endedAtMs: number | null };
// Absent means pending. A null entry is a failed read, retried on the next snapshot.
const Facts = createContext<{ workers: readonly WorkerRecord[]; workerById: ReadonlyMap<string, WorkerRecord>; factsById: ReadonlyMap<string, TaskCardFacts | null> }>({ workers: [], workerById: new Map(), factsById: new Map() });
export const useTaskCardFacts = () => useContext(Facts);

function factsFor(record: TaskRecord): TaskCardFacts {
  return { updatedAtMs: record.updatedAtMs, routing: record.task.routing, progress: record.progress, startedAtMs: record.run?.startedAtMs ?? null, endedAtMs: record.run?.endedAtMs ?? null };
}

export function TaskCardFactsProvider({ tasks, selected, client, workers, children }: {
  readonly tasks: readonly SnapshotTaskSummary[];
  readonly workers: readonly WorkerRecord[];
  readonly selected: TaskRecord | null;
  readonly client: HubClient | null;
  readonly children: ReactNode;
}) {
  const cache = useRef(new Map<string, TaskCardFacts | null>());
  const [loaded, setLoaded] = useState<ReadonlyMap<string, TaskCardFacts | null>>(cache.current);
  useEffect(() => {
    cache.current = new Map();
    setLoaded(cache.current);
  }, [client]);

  useEffect(() => {
    if (!client) return;
    const controller = new AbortController();
    const ids = new Set(tasks.map(task => task.id));
    for (const id of cache.current.keys()) if (!ids.has(id)) cache.current.delete(id);
    if (selected && ids.has(selected.id)) cache.current.set(selected.id, factsFor(selected));
    const queue = tasks.filter(task => {
      const unclaimed = task.status === "queued" || task.status === "held" || task.status === "draft";
      const needsSteps = task.status === "dispatched" && (task.progressSummary?.totalSteps ?? 0) > 0;
      return (unclaimed || needsSteps) && (cache.current.get(task.id)?.updatedAtMs ?? -1) < task.updatedAtMs;
    });
    let next = 0;
    const read = async () => {
      while (!controller.signal.aborted && next < queue.length) {
        const task = queue[next++];
        try {
          const response = await client.getTask(task.id, controller.signal);
          if (controller.signal.aborted) return;
          if ("task" in response && response.task.id === task.id) {
            cache.current.set(task.id, factsFor(response.task));
            setLoaded(new Map(cache.current));
            continue;
          }
        } catch {
          // Snapshot facts remain usable. The next snapshot retries a missing read.
        }
        if (!controller.signal.aborted && !cache.current.has(task.id)) {
          cache.current.set(task.id, null);
          setLoaded(new Map(cache.current));
        }
      }
    };
    for (let i = 0; i < Math.min(3, queue.length); i++) void read();
    return () => controller.abort();
  }, [client, selected, tasks]);

  const value = useMemo(() => {
    if (!selected) return loaded;
    return new Map(loaded).set(selected.id, factsFor(selected));
  }, [loaded, selected]);
  const workerById = useMemo(() => new Map(workers.map(worker => [worker.workerId, worker])), [workers]);
  const context = useMemo(() => ({ workers, workerById, factsById: value }), [workers, workerById, value]);
  return <Facts.Provider value={context}>{children}</Facts.Provider>;
}
