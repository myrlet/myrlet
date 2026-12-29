import { useEffect, useMemo, useState } from "react";
import type { HubClient } from "../../api/client";
import { json } from "../../api/transport";
import type { RoundPage, RoundSummary, SnapshotTaskSummary, SpaceMessagesPage, WorkerRecord } from "../../api/types";
import { capacitySnapshot, metricsModel, type MetricTask } from "../../model/metricsModel";

interface Usage {
  generatedAtMs: number;
  spaceId: string;
  tasks: { total: number };
  rounds: { total: number; durationMs: { median: number | null } };
  tokens: { cacheHitRate: number | null };
}

export interface Sample {
  spaceId: string;
  tasks: readonly SnapshotTaskSummary[];
  workers: readonly WorkerRecord[];
  truncated?: boolean;
}

// Bound both the fan-out and a long-lived session's history. Never treat the
// last page of a partial read as a complete task for unit costs.
async function readTasks(client: HubClient, tasks: MetricTask[], signal: AbortSignal) {
  let index = 0, missing = 0;
  async function next() {
    while (!signal.aborted && index < tasks.length) {
      const t = tasks[index++];
      if (t.status === "finished" || (t.rounds.settled && !t.role)) {
        const detail = await client.getTask(t.id, signal).catch(() => null);
        const record = detail?.task;
        if (record && record.id === t.id && record.task.spaceId === t.spaceId && record.updatedAtMs === t.updatedAtMs) {
          t.role = record.task.role ?? t.role;
          t.claimedAtMs = record.claimedAtMs;
        } else missing++;
      }
      if (signal.aborted || !t.rounds.settled) continue;
      const history: RoundSummary[] = [];
      let after: number | null = null;
      for (let page = 0; page < 5 && !signal.aborted; page++) {
        const result: RoundPage | null = await client.getTaskRounds(t.id, after, 100, signal).catch(() => null);
        if (!result || !result.rounds.length) break;
        const offset = history.length;
        if (result.rounds.some((r, i) => r.taskId !== t.id || r.number !== offset + i + 1)) break;
        history.push(...result.rounds);
        if (history.length >= t.rounds.settled || result.nextAfter !== history.length) break;
        after = result.nextAfter;
      }
      t.history = history;
    }
  }
  await Promise.all([next(), next(), next()]);
  return { tasks, missing };
}

/** One frozen Workspace observation per open or explicit refresh. SSE does
 * not restart the read or change a denominator while the operator is reading. */
export function useMetrics(client: HubClient | null | undefined, source: Sample) {
  const [sample, setSample] = useState(source);
  const [details, setDetails] = useState<Awaited<ReturnType<typeof readTasks>>>();
  const [messages, setMessages] = useState<SpaceMessagesPage | null>();
  const [usage, setUsage] = useState<Usage | null>();
  const [loading, setLoading] = useState(true);
  const { spaceId, workers, tasks } = sample;
  const scoped = useMemo(() => tasks.filter(t => t.spaceId === spaceId)
    .sort((a, b) => b.createdAtMs - a.createdAtMs), [tasks, spaceId]);
  const cohort = useMemo(() => scoped.slice(0, 200), [scoped]);
  const capacity = useMemo(() => capacitySnapshot(workers, tasks, spaceId), [workers, tasks, spaceId]);

  useEffect(() => {
    if (!client || !spaceId) {
      setLoading(false);
      setMessages(null);
      setUsage(null);
      return;
    }
    const controller = new AbortController();
    const { signal } = controller;
    setLoading(true);
    void Promise.all([
      json<Usage>(client.baseUrl, "GET", "/v1/stats/usage", { query: { spaceId }, signal })
        .catch(() => null).then(data => { if (!signal.aborted) setUsage(data?.spaceId === spaceId ? data : null); }),
      client.listSpaceMessages(spaceId, null, signal, 50).catch(() => null).then(page => {
        if (!signal.aborted) setMessages(page && { ...page, messages: page.messages.filter(m => m.spaceId === spaceId && m.visibility === "space") });
      }),
      readTasks(client, cohort.map(t => ({ ...t })), signal).then(data => { if (!signal.aborted) setDetails(data); }),
    ]).then(() => { if (!signal.aborted) setLoading(false); });
    return () => controller.abort();
  }, [client, cohort, spaceId, sample]);

  const model = useMemo(() => metricsModel(details?.tasks ?? cohort, messages?.messages ?? null), [details, cohort, messages]);
  const analyzed = details?.tasks.length ?? cohort.length;
  const partial = sample.truncated || analyzed < scoped.length || (usage && usage.tasks.total !== analyzed);
  return { model, usage, messages, capacity, loading, partial, analyzed, loaded: scoped.length,
    missing: details?.missing, truncated: sample.truncated, refresh: () => setSample({ ...source }) };
}
