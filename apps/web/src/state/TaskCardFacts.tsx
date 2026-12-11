import { createContext, useContext, useEffect, useMemo, useRef, useState } from "react";
import type { ReactNode } from "react";
import type { HubClient } from "../api/client";
import type { SnapshotTaskSummary, TaskRecord } from "../api/types";

/** Only fields omitted from the board snapshot that are needed on a card. */
export type TaskCardFacts = Pick<TaskRecord, "updatedAtMs" | "progress"> & Pick<TaskRecord["task"], "routing">;
const Facts = createContext<ReadonlyMap<string, TaskCardFacts>>(new Map());
export const useTaskCardFacts = () => useContext(Facts);

function factsFor(record: TaskRecord): TaskCardFacts {
  return { updatedAtMs: record.updatedAtMs, routing: record.task.routing, progress: record.progress };
}

export function TaskCardFactsProvider({ tasks, selected, client, children }: {
  readonly tasks: readonly SnapshotTaskSummary[];
  readonly selected: TaskRecord | null;
  readonly client: HubClient | null;
  readonly children: ReactNode;
}) {
  const cache = useRef(new Map<string, TaskCardFacts>());
  const [loaded, setLoaded] = useState<ReadonlyMap<string, TaskCardFacts>>(cache.current);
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
          if (!controller.signal.aborted && "task" in response && response.task.id === task.id) {
            cache.current.set(task.id, factsFor(response.task));
            setLoaded(new Map(cache.current));
          }
        } catch {
          // Snapshot facts remain usable. The next snapshot retries a missing read.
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
  return <Facts.Provider value={value}>{children}</Facts.Provider>;
}
