import { createContext, useContext, useEffect, useMemo, useState } from "react";
import type { ReactNode, RefCallback } from "react";
import type { HubClient } from "../api/client";
import type { InboxTaskSummary, SnapshotTaskSummary, TaskRecord, WorkerRecord } from "../api/types";

import type { TaskRelationIndex } from "../model/taskRelations";
import { selectTaskPresentation } from "../model/taskPresentation";
import { useCardFactReads, type CardInvalidationRef } from "./useCardFactReads";
import type { CardFactsMap, CardRoundsMap } from "./cardFactReads";
import type { TaskTreeSource } from "../model/taskIndex";

const EMPTY_INBOX_SUMMARY: ReadonlyMap<string, InboxTaskSummary> = new Map();
const NO_RECORDS: readonly TaskRecord[] = [];
// Absent means pending. A null entry is a failed read, retried on the next snapshot.
const Facts = createContext<{
  graph?: TaskRelationIndex;
  observeCard?: RefCallback<HTMLElement>;
  nowMs?: number;
  workers: readonly WorkerRecord[];
  workerById: ReadonlyMap<string, WorkerRecord>;
  factsById: CardFactsMap;
  roundsById: CardRoundsMap;
  inboxSummaryByTask: ReadonlyMap<string, InboxTaskSummary>;
  onOpenInboxForTask?: (taskId: string) => void;
}>({
  workers: [],
  workerById: new Map(),
  factsById: new Map(),
  roundsById: new Map(),
  inboxSummaryByTask: EMPTY_INBOX_SUMMARY,
});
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
  invalidateCardsRef,
  chatSpace,
  workers,
  inboxSummaryByTask = EMPTY_INBOX_SUMMARY,
  onOpenInboxForTask,
  children,
}: {
  readonly graph: TaskRelationIndex;
  readonly readingId?: string;
  readonly tree?: readonly TaskRecord[];
  readonly tasks: readonly SnapshotTaskSummary[];
  readonly workers: readonly WorkerRecord[];
  readonly selected: TaskRecord | null;
  readonly client: HubClient | null;
  readonly chatSpace?: string;
  readonly invalidateCardsRef?: CardInvalidationRef;
  readonly inboxSummaryByTask?: ReadonlyMap<string, InboxTaskSummary>;
  readonly onOpenInboxForTask?: (taskId: string) => void;
  readonly children: ReactNode;
}) {
  const { factsById, roundsById, observeCard } = useCardFactReads(client, tasks, readingId, selected, tree, invalidateCardsRef, chatSpace);
  const workerById = useMemo(() => new Map(workers.map((worker) => [worker.workerId, worker])), [workers]);
  const [nowMs, setNowMs] = useState(Date.now);
  useEffect(() => {
    const timer = window.setInterval(() => setNowMs(Date.now()), 5000);
    return () => window.clearInterval(timer);
  }, []);
  const context = useMemo(
    () => ({ graph, nowMs, workers, workerById, factsById, roundsById, observeCard, inboxSummaryByTask, onOpenInboxForTask }),
    [graph, nowMs, workers, workerById, factsById, roundsById, observeCard, inboxSummaryByTask, onOpenInboxForTask],
  );
  return <Facts.Provider value={context}>{children}</Facts.Provider>;
}
