import { createContext, useContext, useLayoutEffect, useMemo, useState } from "react";
import type { ReactNode, RefCallback } from "react";
import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import type { HubClient } from "../api/client";
import type { InboxTaskSummary, SnapshotTaskSummary, TaskRecord, WorkerRecord } from "../api/types";

import { blockingTasksOf, type TaskRelationIndex } from "../model/taskRelations";
import { selectTaskPresentation } from "../model/taskPresentation";
import { useCardFactReads, type CardInvalidationRef } from "./useCardFactReads";
import type { CardFactsMap, CardRoundsMap } from "./cardFactReads";
import type { TaskTreeSource } from "../model/taskIndex";
import { TaskClockProvider } from "./TaskClockContext";

const EMPTY_INBOX_SUMMARY: ReadonlyMap<string, InboxTaskSummary> = new Map();
const EMPTY_FACTS: CardFactsMap = new Map();
const EMPTY_ROUNDS: CardRoundsMap = new Map();
const NO_RECORDS: readonly TaskRecord[] = [];

export interface TaskCardFactsState {
  readonly connected: boolean;
  readonly graph?: TaskRelationIndex;
  readonly observeCard?: RefCallback<HTMLElement>;
  readonly workers: readonly WorkerRecord[];
  readonly workerById: ReadonlyMap<string, WorkerRecord>;
  readonly factsById: CardFactsMap;
  readonly roundsById: CardRoundsMap;
  readonly inboxSummaryByTask: ReadonlyMap<string, InboxTaskSummary>;
  readonly onOpenInboxForTask?: (taskId: string) => void;
}

const DEFAULT_FACTS_STATE: TaskCardFactsState = {
  connected: false,
  workers: [],
  workerById: new Map(),
  factsById: EMPTY_FACTS,
  roundsById: EMPTY_ROUNDS,
  inboxSummaryByTask: EMPTY_INBOX_SUMMARY,
};

const defaultFactsStore = createStore<TaskCardFactsState>(() => DEFAULT_FACTS_STATE);
// Absent means pending. A null entry is a failed read, retried on the next snapshot.
const FactsStoreContext = createContext<StoreApi<TaskCardFactsState>>(defaultFactsStore);

export function useCardFactsSelector<T>(selector: (state: TaskCardFactsState) => T): T {
  return useStore(useContext(FactsStoreContext), selector);
}

export const useTaskCardFacts = (): TaskCardFactsState => useStore(useContext(FactsStoreContext));
export const useTaskCardFact = (taskId: string) => useCardFactsSelector((s) => s.factsById.get(taskId));
export const useTaskInboxSummary = (taskId: string) => useCardFactsSelector((s) => s.inboxSummaryByTask.get(taskId));
export const useObserveCard = () => useCardFactsSelector((s) => s.observeCard);

export function useTaskPresentation(task: TaskTreeSource, worker?: WorkerRecord) {
  const store = useContext(FactsStoreContext);
  const connected = useStore(store, (s) => s.connected);
  const graph = useStore(store, (s) => s.graph);
  const workers = useStore(store, (s) => s.workers);
  const workerById = useStore(store, (s) => s.workerById);
  const fact = useStore(store, (s) => s.factsById.get(task.id));
  const round = useStore(store, (s) => s.roundsById.get(task.id));
  const soleBlockerId = useMemo(() => {
    const blockers = blockingTasksOf(task, graph);
    return blockers.length === 1 ? blockers[0].id : undefined;
  }, [task, graph]);
  const blockerRound = useStore(store, (s) => (soleBlockerId ? s.roundsById.get(soleBlockerId) : undefined));

  return useMemo(() => {
    const effectiveWorkers = workers.length || !worker ? workers : [worker];
    const effectiveWorkerById = workers.length || !worker ? workerById : new Map([[worker.workerId, worker]]);
    const factsById: CardFactsMap = fact !== undefined ? new Map([[task.id, fact]]) : EMPTY_FACTS;
    const roundsById: CardRoundsMap =
      round !== undefined || (soleBlockerId && blockerRound !== undefined)
        ? new Map([
            ...(round !== undefined ? [[task.id, round] as const] : []),
            ...(soleBlockerId && blockerRound !== undefined ? [[soleBlockerId, blockerRound] as const] : []),
          ])
        : EMPTY_ROUNDS;
    return selectTaskPresentation(task, {
      connected,
      graph,
      workers: effectiveWorkers,
      workerById: effectiveWorkerById,
      factsById,
      roundsById,
    });
  }, [task, worker, connected, graph, workers, workerById, fact, round, soleBlockerId, blockerRound]);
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
  const nextState = useMemo<TaskCardFactsState>(
    () => ({ graph, connected, workers, workerById, factsById, roundsById, observeCard, inboxSummaryByTask, onOpenInboxForTask }),
    [graph, connected, workers, workerById, factsById, roundsById, observeCard, inboxSummaryByTask, onOpenInboxForTask],
  );
  const [store] = useState(() => createStore<TaskCardFactsState>(() => nextState));
  useLayoutEffect(() => {
    store.setState(nextState, true);
  }, [store, nextState]);
  return (
    <TaskClockProvider>
      <FactsStoreContext.Provider value={store}>{children}</FactsStoreContext.Provider>
    </TaskClockProvider>
  );
}
