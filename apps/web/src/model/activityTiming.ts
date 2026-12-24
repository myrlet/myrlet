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
export function taskTiming(task: TaskRecord, rounds: readonly RoundSummary[], now: number) {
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
  // A partial page cannot establish totals. Tool time is not wall time.
  const complete = rounds.length === task.rounds.observed && rounds.every((r, i) => r.taskId === task.id && r.number === i + 1);
  const tools = complete && rounds.length && rounds.every(r => r.toolDurationMs != null)
    ? rounds.reduce((total, r) => total + r.toolDurationMs!, 0) : null;
  return { queue, wait: complete ? wait : null, tools };
}
