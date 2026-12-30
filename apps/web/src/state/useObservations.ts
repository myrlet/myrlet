import { useEffect, useMemo, useRef, useState } from "react";
import type { HubClient } from "../api/client";
import type { ToolCallData, RoundSummary, SnapshotTaskSummary } from "../api/types";
import { isLiveState } from "../model/taskState";
import { activityGeneration, roundGeneration } from "./taskEntityCache";
import { sameJson } from "./sameJson";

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

/** Newly decoded summaries, bounded windows and last-row pointers compare by value. */
function sameObservation(left: Observation | undefined, right: Observation): boolean {
  if (left === right) return true;
  if (left === undefined) return false;
  if (left.last?.seq !== right.last?.seq || left.last?.time !== right.last?.time || left.last?.label !== right.last?.label) {
    return false;
  }
  const errors = left.toolErrors;
  const nextErrors = right.toolErrors;
  if ((errors?.size ?? 0) !== (nextErrors?.size ?? 0)) return false;
  if (errors) for (const seq of errors) if (!nextErrors?.has(seq)) return false;
  return sameJson(left.activity, right.activity) && sameJson(left.tools, right.tools) && sameJson(left.rounds, right.rounds);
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
  const cache = useRef(new Map<string, { version: string; roundVersion: string; data: Observation }>());
  const inFlight = useRef(new Map<string, { version: string; controller: AbortController }>());
  const complete = useRef<((incomplete: boolean) => void) | null>(null);
  const [rows, setRows] = useState(new Map<string, Observation>());
  const [retry, setRetry] = useState(0);
  const wanted = useMemo(() => {
    const live = tasks.filter(isLiveState);
    const history = tasks.filter(t => !isLiveState(t) && t.rounds.settled &&
      (!hours || t.updatedAtMs >= Date.now() - hours * 3600000)).sort((a, b) => b.updatedAtMs - a.updatedAtMs);
    const counts = new Map<string, number>();
    return [...live, ...history.filter(t => {
      counts.set(t.spaceId, (counts.get(t.spaceId) ?? 0) + 1);
      return hours || counts.get(t.spaceId)! <= 8;
    }).slice(0, hours ? 120 : 32)];
  }, [tasks, hours]);

  useEffect(() => {
    cache.current.clear();
    setRows(new Map());
    // The map already owns all live reads; a session listener per read would retain
    // completed controllers until the entire session ended.
    return () => {
      for (const entry of inFlight.current.values()) entry.controller.abort();
      inFlight.current.clear();
    };
  }, [client]);

  useEffect(() => {
    const resume = () => { if (!document.hidden) setRetry(v => v + 1); };
    document.addEventListener("visibilitychange", resume);
    return () => document.removeEventListener("visibilitychange", resume);
  }, []);

  useEffect(() => {
    if (!client || !connected) {
      for (const entry of inFlight.current.values()) entry.controller.abort();
      inFlight.current.clear();
      return;
    }
    const refresh = () => setRetry(v => v + 1);

    const ids = new Set(tasks.map(t => t.id));
    let removedAny = false;
    for (const id of cache.current.keys()) {
      if (!ids.has(id)) {
        cache.current.delete(id);
        removedAny = true;
      }
    }

    const wantedVersions = new Map<string, { version: string; roundVersion: string }>();
    for (const t of wanted) {
      const roundVersion = [roundGeneration(client, t.id), t.status, t.rounds.observed, t.rounds.settled, t.updatedAtMs].join("/");
      const version = `${roundVersion}/${t.activityCount}/${activityGeneration(client, t.id)}`;
      wantedVersions.set(t.id, { version, roundVersion });
    }

    // Only abort in-flight requests that are no longer wanted or whose version changed.
    for (const [id, active] of inFlight.current) {
      const nextVersion = wantedVersions.get(id)?.version;
      if (nextVersion === undefined || nextVersion !== active.version) {
        active.controller.abort();
        inFlight.current.delete(id);
      }
    }

    const queue = wanted.filter(t => {
      const { version } = wantedVersions.get(t.id)!;
      if (cache.current.get(t.id)?.version === version) return false;
      if (inFlight.current.get(t.id)?.version === version) return false;
      return true;
    });

    let timer: number | undefined;
    const publish = () => {
      timer = undefined;
      const next = new Map(Array.from(cache.current, ([id, entry]) => [id, entry.data]));
      // An unchanged re-read publishes nothing: every Dispatch consumer keeps its Map.
      setRows(previous => {
        if (previous.size !== next.size) return next;
        for (const [id, data] of next) if (previous.get(id) !== data) return next;
        return previous;
      });
    };
    // Changing the window can cancel a queued publish after reads populated the cache.
    if (removedAny || [...cache.current].some(([id, entry]) => rows.get(id) !== entry.data)) publish();

    const read = async (t: SnapshotTaskSummary, roundVersion: string, signal: AbortSignal) => {
      const previous = cache.current.get(t.id);
      let rounds = previous?.roundVersion === roundVersion ? previous.data.rounds : undefined;
      let sample: Observation | undefined;
      let incomplete = false;
      const tasksToRun: Promise<void>[] = [];
      if (t.status === "running" && t.activityCount > 0) {
        tasksToRun.push(
          lastActivity(client, t, previous?.data, signal)
            .then(value => { sample = value; })
            .catch(() => { incomplete = true; }),
        );
      }
      if (t.rounds.observed && !rounds) {
        tasksToRun.push(
          recentRounds(client, t, signal)
            .then(value => { rounds = value; })
            .catch(() => { incomplete = true; }),
        );
      }
      await Promise.allSettled(tasksToRun);
      if (signal.aborted) return;
      return { incomplete, data: { ...sample, rounds } };
    };
    let again: number | undefined;
    // Surviving requests count against the same two slots and must refill
    // the newest queue, not the one their original Snapshot left behind.
    const pump = () => {
      while (queue.length && inFlight.current.size < 2 && !document.hidden) {
        const t = queue.shift()!;
        const { version, roundVersion } = wantedVersions.get(t.id)!;
        if (inFlight.current.has(t.id) || cache.current.get(t.id)?.version === version) continue;
        const controller = new AbortController();
        inFlight.current.set(t.id, { version, controller });
        void read(t, roundVersion, controller.signal).then(result => {
          if (!result || controller.signal.aborted) return;
          inFlight.current.delete(t.id);
          const previous = cache.current.get(t.id);
          const data = previous !== undefined && sameObservation(previous.data, result.data)
            ? previous.data
            : result.data;
          cache.current.set(t.id, { version: result.incomplete ? "" : version, roundVersion, data });
          complete.current?.(result.incomplete);
        });
      }
    };
    complete.current = incomplete => {
      timer ??= window.setTimeout(publish, 100);
      if (incomplete) again ??= window.setTimeout(refresh, 30000);
      pump();
    };
    pump();
    return () => {
      complete.current = null;
      window.clearTimeout(timer);
      window.clearTimeout(again);
    };
  }, [client, tasks, wanted, retry, connected]);
  return rows;
}
