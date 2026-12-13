import { createContext, useContext, useEffect, useMemo, useState } from "react";
import type { ReactNode, RefCallback } from "react";
import type { HubClient } from "../api/client";
import type { SnapshotTaskSummary, TaskRecord, WorkerRecord } from "../api/types";

import type { TaskRelationIndex } from "../model/taskRelations";
import { selectTaskPresentation } from "../model/taskPresentation";
import { useCardFactReads } from "./useCardFactReads";
import type { CardFactsMap } from "./cardFactReads";
import type { TaskTreeSource } from "../model/taskIndex";

const NO_RECORDS: readonly TaskRecord[] = [];
// Absent means pending. A null entry is a failed read, retried on the next snapshot.
const Facts = createContext<{
  graph?: TaskRelationIndex;
  observeCard?: RefCallback<HTMLElement>;
  nowMs?: number;
  workers: readonly WorkerRecord[];
  workerById: ReadonlyMap<string, WorkerRecord>;
  factsById: CardFactsMap;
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
  graph,
  readingId,
  tree = NO_RECORDS,
  selected,
  client,
  workers,
  children,
}: {
  readonly graph: TaskRelationIndex;
  readonly readingId?: string;
  readonly tree?: readonly TaskRecord[];
  readonly tasks: readonly SnapshotTaskSummary[];
  readonly workers: readonly WorkerRecord[];
  readonly selected: TaskRecord | null;
  readonly client: HubClient | null;
  readonly children: ReactNode;
}) {
  const { factsById, observeCard } = useCardFactReads(client, tasks, readingId, selected, tree);
  const workerById = useMemo(() => new Map(workers.map((worker) => [worker.workerId, worker])), [workers]);
  const [nowMs, setNowMs] = useState(Date.now);
  useEffect(() => {
    const timer = window.setInterval(() => setNowMs(Date.now()), 15000);
    return () => window.clearInterval(timer);
  }, []);
  const context = useMemo(
    () => ({ graph, nowMs, workers, workerById, factsById, observeCard }),
    [graph, nowMs, workers, workerById, factsById, observeCard],
  );
  return <Facts.Provider value={context}>{children}</Facts.Provider>;
}
