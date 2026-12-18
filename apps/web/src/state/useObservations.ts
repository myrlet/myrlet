import { useEffect, useMemo, useRef, useState } from "react";
import type { HubClient } from "../api/client";
import type { RoundSummary, SnapshotTaskSummary } from "../api/types";
import { isLiveState } from "../model/taskState";

export interface Observation {
  rounds?: readonly RoundSummary[];
  last?: { seq: number; time: number; label: string };
}

/** Activity sequences may have gaps. The count is only a lower bound, never a cursor for the last row. */
async function lastActivity(client: HubClient, task: SnapshotTaskSummary, previous: Observation | undefined, signal: AbortSignal) {
  let after: number | undefined = Math.max(0, task.activityCount - 2, (previous?.last?.seq ?? 1) - 1) || undefined;
  for (let page = 0; page < 12; page++) {
    const result = await client.getTaskActivity(task.id, after, 100, signal);
    if (signal.aborted || result.taskId !== task.id) return;
    if (result.nextSeq != null && result.nextSeq > (after ?? -1)) { after = result.nextSeq; continue; }
    const item = result.items.at(-1);
    const time = item?.timestampMs && item.timestampMs > 0 && item.timestampMs <= Date.now() ? item.timestampMs : item?.receivedAtMs;
    if (result.truncated || !item || time == null) return;
    return { seq: item.seq, time, label: item.kind === "toolCall" ? item.data.name.slice(0, 48) : item.kind };
  }
}

async function recentRounds(client: HubClient, task: SnapshotTaskSummary, signal: AbortSignal) {
  const rows: RoundSummary[] = [];
  let after: number | undefined = task.rounds.observed > 100 ? task.rounds.observed - 100 : undefined;
  do {
    const page = await client.getTaskRounds(task.id, after, 100, signal);
    if (signal.aborted) return;
    rows.push(...page.rounds.filter(r => r.taskId === task.id));
    if (!page.rounds.length || !page.nextAfter || page.nextAfter <= (after ?? 0)) break;
    after = page.nextAfter;
  } while (rows.length < 100);
  return rows;
}

/** Keep only recent summaries and one activity stamp. Two reads leave room for SSE, navigation and cards. */
export function useObservations(client: HubClient | null, tasks: readonly SnapshotTaskSummary[], hours: number, connected: boolean) {
  const cache = useRef(new Map<string, { version: string; data: Observation }>());
  const [rows, setRows] = useState(new Map<string, Observation>());
  const [retry, setRetry] = useState(0);
  const wanted = useMemo(() => {
    const live = tasks.filter(isLiveState);
    const history = tasks.filter(t => t.kind === "execution" && !isLiveState(t) && t.rounds.settled &&
      (!hours || t.updatedAtMs >= Date.now() - hours * 3600000)).sort((a,b) => b.updatedAtMs - a.updatedAtMs);
    const counts = new Map<string, number>();
    return [...live, ...history.filter(t => {
      counts.set(t.spaceId, (counts.get(t.spaceId) ?? 0) + 1);
      return hours || counts.get(t.spaceId)! <= 8;
    }).slice(0, hours ? 120 : 32)];
  }, [tasks, hours]);
  useEffect(() => {
    cache.current.clear();
    setRows(new Map());
  }, [client]);
  useEffect(() => {
    if (!client || !connected) return;
    const controller = new AbortController();
    const { signal } = controller;
    const refresh = () => setRetry(v => v + 1);
    const resume = () => { if (!document.hidden) refresh(); };
    document.addEventListener("visibilitychange", resume);
    const queue = [...wanted];
    const ids = new Set(tasks.map(t => t.id));
    for (const id of cache.current.keys()) if (!ids.has(id)) cache.current.delete(id);
    let failed = false;
    let timer: number | undefined;
    const publish = () => {
      timer = undefined;
      setRows(new Map(Array.from(cache.current, ([id, entry]) => [id, entry.data])));
    };
    const run = async () => {
      while (queue.length && !signal.aborted && !document.hidden) {
        const t = queue.shift()!;
        const version = [t.status, t.rounds.observed, t.rounds.settled, t.activityCount, t.updatedAtMs].join("/");
        const old = cache.current.get(t.id);
        if (old?.version === version) continue;
        let last: Observation["last"], rounds: Observation["rounds"];
        let incomplete = false;
        if (t.status === "running" && t.activityCount > 0) {
          try { last = await lastActivity(client, t, old?.data, signal); }
          catch { incomplete = true; }
        }
        if (signal.aborted) return;
        if (t.rounds.observed) {
          try { rounds = await recentRounds(client, t, signal); }
          catch { incomplete = true; }
        }
        if (signal.aborted) return;
        failed ||= incomplete;
        cache.current.set(t.id, { version: incomplete ? "" : version, data: { last, rounds } });
        timer ??= window.setTimeout(publish, 100);
      }
    };
    let again: number | undefined;
    void Promise.all([run(), run()]).then(() => {
      if (!signal.aborted && failed) again = window.setTimeout(refresh, 30000);
    });
    publish();
    return () => {
      controller.abort();
      window.clearTimeout(timer);
      window.clearTimeout(again);
      document.removeEventListener("visibilitychange", resume);
    };
  }, [client, tasks, wanted, retry, connected]);
  return rows;
}
