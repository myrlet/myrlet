import { createContext, useContext, useEffect, useMemo, useRef, useState } from "react";
import type { ReactNode } from "react";
import type { HubClient } from "../api/client";
import type { SnapshotTaskSummary, TaskRecord, WorkerRecord } from "../api/types";

import { buildTaskRelationIndex, selectTaskPresentation } from "../model/taskPresentation";
import { cardFacts as factsFor } from "../model/triage";
import { partitionTopologyTasks } from "../model/topologyPartition";
import type { TaskTreeSource } from "../model/taskIndex";

type TaskCardFacts = ReturnType<typeof factsFor>;
// Absent means pending. A null entry is a failed read, retried on the next snapshot.
const Facts = createContext<{
  graph?: ReturnType<typeof buildTaskRelationIndex>;
  nowMs?: number;
  workers: readonly WorkerRecord[];
  workerById: ReadonlyMap<string, WorkerRecord>;
  factsById: ReadonlyMap<string, TaskCardFacts | null>;
}>({ workers: [], workerById: new Map(), factsById: new Map() });
export const useTaskCardFacts = () => useContext(Facts);

export function useTaskPresentation(task: TaskTreeSource, worker?: WorkerRecord) {
  const context = useTaskCardFacts();
  return selectTaskPresentation(
    task,
    context.workers.length || !worker
      ? context
      : {
          ...context,
          workers: [worker],
          workerById: new Map([[worker.workerId, worker]]),
        },
  );
}

export function TaskCardFactsProvider({
  tasks,
  graphTasks = tasks,
  selected,
  client,
  workers,
  children,
}: {
  readonly graphTasks?: readonly SnapshotTaskSummary[];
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
    let frame: number | undefined;
    const publish = () => {
      if (frame !== undefined) return;
      frame = requestAnimationFrame(() => {
        frame = undefined;
        setLoaded(new Map(cache.current));
      });
    };
    const ids = new Set(tasks.map((task) => task.id));
    for (const id of cache.current.keys()) if (!ids.has(id)) cache.current.delete(id);
    if (selected && ids.has(selected.id)) cache.current.set(selected.id, factsFor(selected));
    publish();
    const queue = partitionTopologyTasks(tasks).canvasTasks.filter(
      (task) => (cache.current.get(task.id)?.updatedAtMs ?? -1) < task.updatedAtMs,
    );
    let next = 0;
    const read = async () => {
      while (!controller.signal.aborted && next < queue.length) {
        const task = queue[next++];
        try {
          const response = await client.getTask(task.id, controller.signal);
          if (controller.signal.aborted) return;
          if ("task" in response && response.task.id === task.id) {
            cache.current.set(task.id, factsFor(response.task));
            publish();
            continue;
          }
        } catch {
          // Snapshot facts remain usable. The next snapshot retries a missing read.
        }
        if (!controller.signal.aborted && !cache.current.get(task.id)) {
          cache.current.set(task.id, null);
          publish();
        }
      }
    };
    for (let i = 0; i < Math.min(3, queue.length); i++) void read();
    return () => {
      controller.abort();
      if (frame !== undefined) cancelAnimationFrame(frame);
    };
  }, [client, selected, tasks]);

  const value = useMemo(() => {
    if (!selected) return loaded;
    return new Map(loaded).set(selected.id, factsFor(selected));
  }, [loaded, selected]);
  const workerById = useMemo(() => new Map(workers.map((worker) => [worker.workerId, worker])), [workers]);
  const graph = useMemo(() => buildTaskRelationIndex(graphTasks), [graphTasks]);
  const [nowMs, setNowMs] = useState(Date.now);
  useEffect(() => {
    const timer = window.setInterval(() => setNowMs(Date.now()), 15000);
    return () => window.clearInterval(timer);
  }, []);
  const context = useMemo(
    () => ({ graph, nowMs, workers, workerById, factsById: value }),
    [graph, nowMs, workers, workerById, value],
  );
  return <Facts.Provider value={context}>{children}</Facts.Provider>;
}
