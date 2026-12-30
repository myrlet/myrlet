import { WorkerSamples } from "./WorkerSamples";
import { createContext, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import type { HubClient } from "../api/client";
import type { SnapshotTaskSummary, SpaceMessage } from "../api/types";
import { estimates, pullRequests, reviewStates, type Estimate } from "../model/dispatch";
import { targetTask } from "../model/chatTargets";
import { useCardFactsSelector } from "./TaskCardFacts";
import { useObservations, type Observation } from "./useObservations";
import { useReviewHistory, useVisit } from "./useVisit";
import type { useSpaceFeed } from "./useSpaceFeed";

type TimelineWindow = 0 | "auto" | 2 | 12;

export interface DispatchState {
  readonly tasks: readonly SnapshotTaskSummary[];
  readonly noticeTasks: readonly SnapshotTaskSummary[];
  readonly byId: ReadonlyMap<string, SnapshotTaskSummary>;
  readonly observations: ReadonlyMap<string, Observation>;
  readonly estimates: ReadonlyMap<string, Estimate>;
  readonly prs: ReturnType<typeof pullRequests>;
  readonly reviews: ReturnType<typeof reviewStates>;
  readonly visit?: ReturnType<typeof useVisit>;
  readonly partialHistory?: boolean;
  readonly pulses: ReadonlySet<string>;
  readonly messages: readonly SpaceMessage[];
  readonly connected: boolean;
  readonly timelineWindow: TimelineWindow;
  readonly setTimelineWindow: (window: TimelineWindow) => void;
  readonly inspect?: (id: string) => void;
}

const DEFAULT_DISPATCH_STATE: DispatchState = {
  tasks: [],
  noticeTasks: [],
  byId: new Map(),
  observations: new Map(),
  estimates: new Map(),
  prs: new Map(),
  reviews: new Map(),
  connected: false,
  pulses: new Set(),
  messages: [],
  timelineWindow: 0,
  setTimelineWindow: () => {},
};

const defaultDispatchStore = createStore<DispatchState>(() => DEFAULT_DISPATCH_STATE);
const DispatchStoreContext = createContext<StoreApi<DispatchState>>(defaultDispatchStore);

export function useDispatchSelector<T>(selector: (state: DispatchState) => T): T {
  return useStore(useContext(DispatchStoreContext), selector);
}

export const useDispatchFacts = (): DispatchState => useStore(useContext(DispatchStoreContext));
export const useTaskObservation = (taskId: string) => useDispatchSelector((s) => s.observations.get(taskId));
export const useTaskPulse = (taskId: string) => useDispatchSelector((s) => s.pulses.has(taskId));
export const useTaskEstimate = (taskId: string) => useDispatchSelector((s) => s.estimates.get(taskId));
export const useTaskDispatchById = (taskId: string) => useDispatchSelector((s) => s.byId.get(taskId));
export const useDispatchInspect = () => useDispatchSelector((s) => s.inspect);

export function DispatchProvider({ client, connected, tasks, noticeTasks = tasks, feed, inspect, children, byWorker }: {
  client: HubClient | null; connected: boolean; tasks: readonly SnapshotTaskSummary[];
  noticeTasks?: readonly SnapshotTaskSummary[];
  feed: ReturnType<typeof useSpaceFeed>; inspect: (id: string) => void; children: ReactNode; byWorker: boolean;
}) {
  const factsById = useCardFactsSelector((s) => s.factsById);
  const workers = useCardFactsSelector((s) => s.workers);
  const [timelineWindow, setTimelineWindow] = useState<TimelineWindow>(0);
  const hours = timelineWindow === "auto" ? 12 : timelineWindow;
  const observations = useObservations(client, tasks, byWorker ? hours : 0, connected);
  const forecast = useMemo(() => estimates(tasks, observations, Date.now()), [tasks, observations]);
  const resolved = useMemo(() => tasks.map(t => {
    const facts = factsById.get(t.id);
    return !t.handle && facts?.handle && facts.updatedAtMs >= t.updatedAtMs ? { ...t, handle: facts.handle } : t;
  }), [tasks, factsById]);
  const byId = useMemo(() => new Map(resolved.map(t => [t.id, t])), [resolved]);
  const prs = useMemo(() => pullRequests(factsById, tasks), [factsById, tasks]);
  const visit = useVisit();
  const history = useReviewHistory(client, feed, visit?.since);
  const reviews = useMemo(() => reviewStates(history.rows ? [...history.rows, ...feed.messages] : feed.messages, prs, observations),
    [history.rows, feed.messages, prs, observations]);
  const [pulses, pulse] = useState(new Set<string>());
  const targets = useRef(resolved);
  targets.current = resolved;
  useEffect(() => {
    const ids = new Set<string>();
    for (const m of feed.arrivals) for (const d of m.deliveries) {
      if (d.outcome !== "appended") continue;
      const target = targetTask(m, d.target, targets.current);
      if (target) ids.add(target.id);
    }
    // Don't invalidate every card again when a passive message has no pulse to clear.
    pulse(previous => !ids.size && !previous.size ? previous : ids);
    if (!ids.size) return;
    const timer = window.setTimeout(() => pulse(new Set()), 1500);
    return () => window.clearTimeout(timer);
  }, [feed.arrivals]);
  const nextState = useMemo<DispatchState>(
    () => ({
      tasks: resolved,
      noticeTasks,
      byId,
      observations,
      estimates: forecast,
      prs,
      reviews,
      visit,
      partialHistory: history.partial,
      pulses,
      connected,
      timelineWindow,
      setTimelineWindow,
      messages: feed.messages,
      inspect,
    }),
    [resolved, noticeTasks, byId, observations, forecast, prs, reviews, visit, history.partial, pulses, connected, timelineWindow, feed.messages, inspect],
  );
  const [store] = useState(() => createStore<DispatchState>(() => nextState));
  useLayoutEffect(() => {
    store.setState(nextState, true);
  }, [store, nextState]);
  return (
    <DispatchStoreContext.Provider value={store}>
      <WorkerSamples workers={workers} session={connected ? client : null}>{children}</WorkerSamples>
    </DispatchStoreContext.Provider>
  );
}
