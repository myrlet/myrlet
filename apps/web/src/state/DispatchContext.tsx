import { WorkerSamples } from "./WorkerSamples";
import { createContext, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import type { HubClient } from "../api/client";
import type { SnapshotTaskSummary, SpaceMessage } from "../api/types";
import { estimates, pullRequests, reviewStates, type Estimate } from "../model/dispatch";
import { targetTask } from "../model/chatTargets";
import { useTaskCardFacts } from "./TaskCardFacts";
import { useObservations, type Observation } from "./useObservations";
import { useReviewHistory, useVisit } from "./useVisit";
import type { useSpaceFeed } from "./useSpaceFeed";

type TimelineWindow = 0 | "auto" | 2 | 12;

const Dispatch = createContext<{
  tasks: readonly SnapshotTaskSummary[];
  noticeTasks: readonly SnapshotTaskSummary[];
  byId: ReadonlyMap<string, SnapshotTaskSummary>;
  observations: ReadonlyMap<string, Observation>;
  estimates: ReadonlyMap<string, Estimate>;
  prs: ReturnType<typeof pullRequests>;
  reviews: ReturnType<typeof reviewStates>;
  visit?: ReturnType<typeof useVisit>;
  partialHistory?: boolean;
  pulses: ReadonlySet<string>;
  messages: readonly SpaceMessage[];
  connected: boolean;
  timelineWindow: TimelineWindow;
  setTimelineWindow: (window: TimelineWindow) => void;
  inspect?: (id: string) => void;
}>({ tasks: [], noticeTasks: [], byId: new Map(), observations: new Map(), estimates: new Map(), prs: new Map(), reviews: new Map(),
  connected: false, pulses: new Set(), messages: [], timelineWindow: 0, setTimelineWindow: () => {} });
export const useDispatchFacts = () => useContext(Dispatch);

export function DispatchProvider({ client, connected, tasks, noticeTasks = tasks, feed, inspect, children, byWorker }: {
  client: HubClient | null; connected: boolean; tasks: readonly SnapshotTaskSummary[];
  noticeTasks?: readonly SnapshotTaskSummary[];
  feed: ReturnType<typeof useSpaceFeed>; inspect: (id: string) => void; children: ReactNode; byWorker: boolean;
}) {
  const { factsById, workers } = useTaskCardFacts();
  const [timelineWindow, setTimelineWindow] = useState<TimelineWindow>(0);
  const hours = timelineWindow === "auto" ? 12 : timelineWindow;
  const observations = useObservations(client, tasks, byWorker ? hours : 0, connected);
  const forecast = useMemo(() => estimates(tasks, observations, Date.now()), [tasks, observations]);
  const resolved = useMemo(() => tasks.map(t => {
    const facts = factsById.get(t.id);
    return !t.handle && facts?.handle && facts.updatedAtMs >= t.updatedAtMs ? { ...t, handle: facts.handle } : t;
  }), [tasks, factsById]);
  const byId = useMemo(() => new Map(resolved.map(t => [t.id,t])), [resolved]);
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
  const value = useMemo(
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
  return <Dispatch.Provider value={value}>
    <WorkerSamples workers={workers} session={connected ? client : null}>{children}</WorkerSamples>
  </Dispatch.Provider>;
}
