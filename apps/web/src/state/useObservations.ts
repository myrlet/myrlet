import { useEffect, useMemo, useRef, useState } from "react";
import type { HubClient } from "../api/client";
import type { ToolCallData, RoundSummary, SnapshotTaskSummary } from "../api/types";
import { isLiveState } from "../model/taskState";

function toolReport(seq: number, data: ToolCallData) {
  const input = data.input && typeof data.input === "object" ? data.input as Record<string, unknown> : {};
  const hint = [input.description, input.command, input.cmd, input.file_path, input.path, input.pattern]
    .find((value): value is string => typeof value === "string" && !!value.trim());
  const summary = [data.name, hint?.trim().split("\n")[0]].filter(Boolean).join(" · ").slice(0, 128);
  return { seq, summary, durationMs: data.durationMs, status: data.status, error: data.isError === true };
}

export interface Observation {
  rounds?: readonly RoundSummary[];
  activity?: readonly [seq: number, time: number][];
  tools?: readonly ReturnType<typeof toolReport>[];
  toolErrors?: ReadonlySet<number>;
  last?: { seq: number; time: number; label: string };
}

/** Activity sequences may have gaps. The count is only a lower bound, never a cursor for the last row. */
async function lastActivity(client: HubClient, task: SnapshotTaskSummary, previous: Observation | undefined, signal: AbortSignal) {
  const stamps = new Map(previous?.activity);
  const tools = new Map(previous?.tools?.map(t => [t.seq, t]));
  const errors = new Set(previous?.toolErrors);
  // Re-read the tail to catch in-place completion and error updates on existing seqs.
  let after: number | undefined = Math.max(0, task.activityCount - 100, (previous?.last?.seq ?? 0) - 100) || undefined;
  for (let page = 0; page < 12; page++) {
    const result = await client.getTaskActivity(task.id, after, 100, signal);
    if (signal.aborted || result.taskId !== task.id) return;
    const now = Date.now();
    for (const row of result.items) {
      errors.delete(row.seq);
      tools.delete(row.seq);
      if (row.kind === "toolCall") {
        if (row.data.isError) errors.add(row.seq);
        tools.set(row.seq, toolReport(row.seq, row.data));
      }
      const at = row.timestampMs && row.timestampMs > 0 && row.timestampMs <= now ? row.timestampMs : row.receivedAtMs;
      if (at != null && at <= now) stamps.set(row.seq, at);
    }
    if (result.nextSeq != null && result.nextSeq > (after ?? -1)) { after = result.nextSeq; continue; }
    const item = result.items.at(-1);
    const time = item && stamps.get(item.seq);
    if (result.truncated || !item || time == null) return;
    const activity = [...stamps].sort(([a], [b]) => a - b).slice(-100);
    const toolErrors = new Set(activity.filter(([seq]) => errors.has(seq)).map(([seq]) => seq));
    return { activity, toolErrors, tools: [...tools.values()].sort((a,b) => a.seq - b.seq).slice(-2), last: { seq: item.seq, time, label: item.kind === "toolCall" ? item.data.name.slice(0, 48) : item.kind } };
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

/** Keep only recent summaries and a bounded activity window. Two reads leave room for SSE, navigation and cards. */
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
        let sample: Observation | undefined, rounds: Observation["rounds"];
        let incomplete = false;
        if (t.status === "running" && t.activityCount > 0) {
          try { sample = await lastActivity(client, t, old?.data, signal); }
          catch { incomplete = true; }
        }
        if (signal.aborted) return;
        if (t.rounds.observed) {
          try { rounds = await recentRounds(client, t, signal); }
          catch { incomplete = true; }
        }
        if (signal.aborted) return;
        failed ||= incomplete;
        cache.current.set(t.id, { version: incomplete ? "" : version, data: { ...sample, rounds } });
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
