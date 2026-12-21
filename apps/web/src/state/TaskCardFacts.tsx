import { createContext, useContext, useMemo } from "react";
import type { ReactNode, RefCallback } from "react";
import type { HubClient } from "../api/client";
import type { InboxTaskSummary, SnapshotTaskSummary, TaskRecord, WorkerRecord } from "../api/types";

import type { TaskRelationIndex } from "../model/taskRelations";
import { selectTaskPresentation } from "../model/taskPresentation";
import { useCardFactReads, type CardInvalidationRef } from "./useCardFactReads";
import type { CardFactsMap, CardRoundsMap } from "./cardFactReads";
import type { TaskTreeSource } from "../model/taskIndex";
import { TaskClockProvider, useTaskClock } from "./TaskClockContext";

const EMPTY_INBOX_SUMMARY: ReadonlyMap<string, InboxTaskSummary> = new Map();
const NO_RECORDS: readonly TaskRecord[] = [];
// Absent means pending. A null entry is a failed read, retried on the next snapshot.
const Facts = createContext<{
  connected: boolean;
  graph?: TaskRelationIndex;
  observeCard?: RefCallback<HTMLElement>;
  workers: readonly WorkerRecord[];
  workerById: ReadonlyMap<string, WorkerRecord>;
  factsById: CardFactsMap;
  roundsById: CardRoundsMap;
  inboxSummaryByTask: ReadonlyMap<string, InboxTaskSummary>;
  onOpenInboxForTask?: (taskId: string) => void;
}>({
  connected: false,
  workers: [],
  workerById: new Map(),
  factsById: new Map(),
  roundsById: new Map(),
  inboxSummaryByTask: EMPTY_INBOX_SUMMARY,
});
export const useTaskCardFacts = () => useContext(Facts);

export function useTaskPresentation(task: TaskTreeSource, worker?: WorkerRecord) {
  const context = useTaskCardFacts();
  const nowMs = useTaskClock();
  return selectTaskPresentation(
    task,
    context.workers.length || !worker
      ? context
      : {
      ...context,
      nowMs,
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
  connected = false,
  workers,
  inboxSummaryByTask = EMPTY_INBOX_SUMMARY,
  onOpenInboxForTask,
  children,
}: {
  readonly graph: TaskRelationIndex;
  readonly connected?: boolean;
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
  const context = useMemo(
    () => ({ graph, connected, workers, workerById, factsById, roundsById, observeCard, inboxSummaryByTask, onOpenInboxForTask }),
    [graph, connected, workers, workerById, factsById, roundsById, observeCard, inboxSummaryByTask, onOpenInboxForTask],
  );
  return <TaskClockProvider><Facts.Provider value={context}>{children}</Facts.Provider></TaskClockProvider>;
}
