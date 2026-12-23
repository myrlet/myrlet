import type { ActivityItem, RoundSummary, TaskRecord } from "../api/types";

/** One item's reported duration, only when it is a finite non-negative value. */
export function activityDurationMs(item: ActivityItem): number | null {
  const value = (item.data as { durationMs?: number | null }).durationMs;
  return value != null && Number.isFinite(value) && value >= 0 ? value : null;
}

/**
 * Give every timed row in a Round one shared scale without inventing an end
 * time. A settled Round uses its observed span, or the loaded reported sum
 * when overlapping calls exceed that span. An open or unknown-boundary Round
 * falls back to the loaded reported sum.
 */
export function activityDurationReferences(
  items: readonly ActivityItem[],
  rounds: readonly RoundSummary[],
): ReadonlyMap<number, number> {
  const spans = new Map<number, number>();
  for (const round of rounds) {
    if (round.endedAtMs == null || round.endedAtMs < round.startedAtMs) continue;
    spans.set(round.number, round.endedAtMs - round.startedAtMs);
  }
  const totals = new Map<number | "unknown", number>();
  for (const item of items) {
    const ms = activityDurationMs(item);
    if (ms == null) continue;
    const key = item.roundNumber ?? "unknown";
    totals.set(key, (totals.get(key) ?? 0) + ms);
  }
  const references = new Map<number, number>();
  for (const item of items) {
    if (activityDurationMs(item) == null) continue;
    const total = item.roundNumber == null
      ? totals.get("unknown") ?? 0
      : Math.max(spans.get(item.roundNumber) ?? 0, totals.get(item.roundNumber) ?? 0);
    references.set(item.seq, total);
  }
  return references;
}

/** Cumulative reported spans, not a partition of wall time. Concurrent calls can overlap. */
export function activityTiming(task: TaskRecord, rounds: readonly RoundSummary[], items: readonly ActivityItem[], now: number) {
  const { createdAtMs, claimedAtMs } = task;
  const queue = claimedAtMs != null && claimedAtMs >= createdAtMs ? claimedAtMs - createdAtMs : null;
  let wait: number | null = null;
  for (const [i, round] of rounds.entries()) {
    if (round.taskId !== task.id || round.reason !== "idle" || round.endedAtMs == null) continue;
    const next = rounds[i + 1];
    const end = next?.number === round.number + 1 && next.taskId === task.id ? next.startedAtMs
      : !next && task.workerOnline && task.status === "idle" && task.rounds.observed === round.number ? now : null;
    if (end != null && end >= round.endedAtMs) wait = (wait ?? 0) + end - round.endedAtMs;
  }
  let reasoning: number | null = null, toolTime: number | null = null;
  const calls: { seq: number; name: string; ms: number; error: boolean }[] = [];
  for (const item of items) {
    if (item.kind !== "toolCall" && item.kind !== "reasoning") continue;
    const ms = item.data.durationMs;
    if (ms == null || !Number.isFinite(ms) || ms < 0) continue;
    if (item.kind === "reasoning") reasoning = (reasoning ?? 0) + ms;
    else {
      toolTime = (toolTime ?? 0) + ms;
      calls.push({ seq: item.seq, name: item.data.name, ms, error: item.data.isError === true });
    }
  }
  const spans = [
    { key: "queue", label: "Queue", ms: queue, detail: "Created to claimed, including any prerequisite wait" },
    { key: "llm", label: "Reasoning", ms: reasoning, detail: "Reported reasoning only. Full model time is unavailable" },
    { key: "tools", label: "Tools", ms: toolTime, detail: "Sum of reported tool durations. Parallel calls may overlap" },
    { key: "wait", label: "Wait", ms: wait, detail: "Observed idle gaps between rounds and current idle wait" },
  ];
  return { spans, calls };
}
