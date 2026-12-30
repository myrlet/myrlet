import type { RoundSummary, SnapshotTaskSummary, SpaceMessage, WorkerRecord } from "../api/types";
import { holdsClaim } from "./taskState";
import { isWorkerSchedulable, workerLabel } from "./workerPresence";

export interface MetricTask extends SnapshotTaskSummary {
  claimedAtMs?: number | null;
  history?: readonly RoundSummary[];
}

const sum = (values: number[]) => values.reduce((a, b) => a + b, 0);
const known = (n: number | null | undefined): n is number => n != null && Number.isFinite(n) && n >= 0;
const ratio = (part: number, total: number) => total > 0 ? part / total : null;

/** Hub percentiles use nearest rank, not interpolation. */
function median(values: number[]) {
  const sorted = values.filter(known).sort((a, b) => a - b);
  return sorted[Math.ceil(sorted.length / 2) - 1] ?? null;
}

function group<T>(rows: T[], key: (row: T) => string) {
  const groups = new Map<string, T[]>();
  for (const row of rows) {
    const name = key(row);
    if (!groups.has(name)) groups.set(name, []);
    groups.get(name)!.push(row);
  }
  return Array.from(groups.entries());
}

function timing(task: MetricTask) {
  const { createdAtMs: start, claimedAtMs: claim, finishedAtMs: end, rounds } = task;
  if (!known(start) || !known(claim) || !known(end) || !known(rounds.activeMs) ||
      claim < start || rounds.activeMs > end - claim || rounds.observed !== rounds.settled) return [];
  return [{ task, queue: claim - start, active: rounds.activeMs, wait: end - claim - rounds.activeMs, wall: end - start }];
}

function wallRow(label: string, rows: ReturnType<typeof timing>) {
  const queue = sum(rows.map(r => r.queue));
  const active = sum(rows.map(r => r.active));
  const wait = sum(rows.map(r => r.wait));
  return { label, rows, queue, active, wait, total: queue + active + wait,
    p50: (["queue", "active", "wait", "wall"] as const).map(key => median(rows.map(r => r[key]))),
  };
}

function settled(task: MetricTask) {
  const history = task.history ?? [];
  return history.filter(r => r.taskId === task.id && r.number > 0 && r.number <= task.rounds.settled &&
    known(r.startedAtMs) && known(r.endedAtMs)).map(r => {
    const { inputTokens: input, outputTokens: output, cacheReadTokens: cache } = r.usage ?? {};
    return { task, number: r.number, active: Math.max(0, r.endedAtMs! - r.startedAtMs), input, cache,
      uncached: known(input) && known(output) ? input + output : null };
  });
}

/** A reported task sum need not cover every round. Verify each pair independently. */
function cost(task: MetricTask) {
  const rounds = settled(task);
  const complete = rounds.length > 0 && rounds.length === task.rounds.observed &&
    rounds.every((r, i) => r.number === i + 1);
  const paired = complete && rounds.every(r => known(r.input) && known(r.cache));
  return { task, rounds, active: task.rounds.activeMs,
    uncached: complete && rounds.every(r => known(r.uncached)) ? sum(rounds.map(r => r.uncached!)) : null,
    input: paired ? sum(rounds.map(r => r.input!)) : null,
    cache: paired ? sum(rounds.map(r => r.cache!)) : null };
}

function efficiency(label: string, tasks: MetricTask[]) {
  const costs = tasks.map(cost);
  const uncached = costs.map(t => t.uncached).filter(known);
  const cache = costs.map(t => t.cache).filter(known);
  const input = costs.map(t => t.input).filter(known);
  return { label, tasks, active: median(tasks.map(t => t.rounds.activeMs)), rounds: median(tasks.map(t => t.rounds.observed)),
    usageN: uncached.length, uncached: ratio(sum(uncached), uncached.length), cacheN: cache.length,
    hit: ratio(sum(cache), sum(cache) + sum(input)) };
}

function escalation(label: string, tasks: MetricTask[]) {
  const rounds = tasks.flatMap(settled);
  return [1, 2, 3, 4].map(number => {
    const pool = rounds.filter(r => Math.min(4, r.number) === number);
    const usage = pool.map(r => r.uncached).filter(known);
    const cache = pool.map(r => r.cache).filter(known);
    return { label, bucket: number === 4 ? "R4+" : `R${number}`, pool, active: median(pool.map(r => r.active)),
      uncached: median(usage), usageN: usage.length, cache: median(cache), cacheN: cache.length };
  });
}

type Observation = { active: number; uncached: number | null };
function share<T extends Observation>(all: T[], included: (item: T) => boolean) {
  const part = all.filter(included);
  const usage = all.filter(t => known(t.uncached));
  const reported = usage.filter(included);
  return { count: part.length, total: all.length, usageN: reported.length, usageTotal: usage.length,
    active: ratio(sum(part.map(t => t.active)), sum(all.map(t => t.active))),
    uncached: part.length && !reported.length ? null : ratio(sum(reported.map(t => t.uncached!)), sum(usage.map(t => t.uncached!))) };
}

const role = (t: MetricTask) => t.role?.trim() || "Unspecified";
const DEV_ROLES = new Set(["dev", "dev-codex", "backend", "ui", "frontend", "fullstack"]);
export function metricsModel(tasks: MetricTask[], messages: Pick<SpaceMessage, "deliveries">[] | null) {
  const finished = tasks.filter(t => t.status === "finished");
  const timed = finished.flatMap(timing).sort((a, b) => b.wait - a.wait);
  // Implementation roles are the report's development cohort. Standing review
  // or audit sessions are not evidence of rework.
  const dev = finished.filter(t => DEV_ROLES.has(role(t)) && t.rounds.observed > 0).map(cost);
  const rounds = group(tasks.filter(t => t.rounds.settled > 0), role).flatMap(([name, rows]) => escalation(name, rows));
  const devRounds = sum(dev.map(t => t.task.rounds.settled));
  const incremental = share(dev.flatMap(t => t.rounds), r => r.number >= 3);
  // A missing final page can selectively hide R3+. Do not report that as zero rework.
  if (incremental.total !== devRounds) incremental.active = incremental.uncached = null;
  const deliveries = messages?.flatMap(m => m.deliveries);
  return {
    finished: finished.length,
    wall: [wallRow("All roles", timed), ...group(timed, r => role(r.task)).map(([name, rows]) => wallRow(name, rows))],
    units: group(finished, role).map(([name, rows]) => efficiency(name, rows)),
    rounds, measuredRounds: sum(rounds.map(r => r.pool.length)),
    expectedRounds: sum(tasks.map(t => t.rounds.settled)),
    clean: share(dev, t => t.task.rounds.observed <= 2),
    whole: share(dev, t => t.task.rounds.observed >= 3),
    incremental, devRounds,
    failed: tasks.filter(t => t.status === "failed"), cancelled: tasks.filter(t => t.status === "cancelled"),
    deliveries: deliveries && group(deliveries, d => d.outcome),
  };
}

/** Worker inventory is global. Never subtract Space claims from fleet slots. */
export function capacitySnapshot(workers: readonly WorkerRecord[], tasks: readonly SnapshotTaskSummary[], spaceId: string) {
  const rows = workers.map(worker => {
    const { activeTasks: used, online, draining } = worker;
    const slots = worker.inventory?.slots ?? null;
    const claims = tasks.filter(t => t.claimedWorkerId === worker.workerId && holdsClaim(t));
    const ids = new Set(claims.map(t => t.slotId));
    const conflict = used !== claims.length || ids.size !== used || ids.has(null) || (slots != null && used > slots);
    const state = !online ? "Stale · Offline" : !isWorkerSchedulable(worker) ? "Unavailable" : draining ? "Draining"
      : !slots ? "Unknown capacity" : conflict ? "Unreconciled" : "Online";
    const running = claims.filter(t => t.status === "running").length;
    const idle = claims.filter(t => t.status === "idle").length;
    const order = state === "Online" && slots && slots <= 12
      ? Array.from({ length: slots }, (_, i) => claims.find(t => t.slotId === `slot-${i + 1}`)?.status)
      : null;
    const cells = order && order.filter(Boolean).length === used ? order : null;
    return { cells, label: workerLabel(worker), workerId: worker.workerId, state, used, slots, running, idle,
      other: claims.length - running - idle, free: state === "Online" ? slots! - used : null };
  });
  const available = rows.filter(w => w.free != null);
  const queued = tasks.filter(t => t.spaceId === spaceId && t.status === "queued").length;
  return { rows, queued, counted: available.length,
    running: available.length ? sum(available.map(w => w.running)) : null,
    idle: available.length ? sum(available.map(w => w.idle)) : null,
    other: available.length ? sum(available.map(w => w.other)) : null,
    free: available.length ? sum(available.map(w => w.free!)) : null };
}
