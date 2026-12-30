import type { RoundSummary, SnapshotTaskSummary, SpaceMessage, WorkerRecord } from "../api/types";
import { holdsClaim, isTaskTerminal } from "./taskState";
import { ratioPercent } from "./workerMetrics";
import { isWorkerOnline } from "./workerPresence";
import type { ClassifiedLink } from "./triage";

export type Sample = { rounds?: readonly RoundSummary[]; last?: { time: number; label: string } };
type Facts = { links: readonly ClassifiedLink[]; updatedAtMs: number; tags?: readonly string[]; failed?: boolean };
export type FactsMap = ReadonlyMap<string, Facts | null>;
export const minutes = (ms: number) => ms >= 3600000 ? `${Number((ms / 3600000).toFixed(1))}h` : `${Math.max(1, Math.ceil(ms / 60000))}m`;
export function age(ms: number) {
  if (ms < 60000) return `${Math.floor(ms / 1000)}s`;
  const elapsed = Math.floor(ms / 60000);
  return elapsed < 60 ? `${elapsed}m` : `${Math.floor(elapsed / 60)}h ${elapsed % 60}m`;
}

/** Hub activeMs only sums settled rounds. Add the open interval once, while online. */
export function liveActiveMs(task: Pick<SnapshotTaskSummary, "id" | "status" | "rounds" | "workerOnline">, sample: Sample | undefined, now: number) {
  const last = sample?.rounds?.at(-1);
  if (task.status !== "running" || !task.workerOnline || !last || last.taskId !== task.id || last.number !== task.rounds.current ||
      last.endedAtMs != null || last.startedAtMs > now) return task.rounds.activeMs;
  return task.rounds.activeMs + now - last.startedAtMs;
}

export function reviewerTags(tags?: readonly string[]) {
  return tags?.some(tag => /^(?:review(?:er)?|role:(?:[a-z0-9]+-)*review(?:er)?(?:-|$))/i.test(tag)) ?? false;
}
export function slotMix(workers: readonly WorkerRecord[], tasks: readonly SnapshotTaskSummary[]) {
  const byWorker = new Map<string, { assigned: number; running: number; idle: number }>();
  for (const t of tasks) {
    if (!t.claimedWorkerId || !holdsClaim(t)) continue;
    let bucket = byWorker.get(t.claimedWorkerId);
    if (!bucket) {
      bucket = { assigned: 0, running: 0, idle: 0 };
      byWorker.set(t.claimedWorkerId, bucket);
    }
    bucket.assigned++;
    if (t.status === "running") bucket.running++;
    else if (t.status === "idle") bucket.idle++;
  }
  let running = 0, idle = 0, occupied = 0, slots = 0, draining = 0;
  for (const w of workers) {
    if (!isWorkerOnline(w) || w.approval !== "approved" || !w.inventory) continue;
    const count = Math.min(w.activeTasks, w.inventory.slots);
    occupied += count;
    slots += w.inventory.slots;
    if (w.draining) draining += w.inventory.slots - count;
    const bucket = byWorker.get(w.workerId);
    if (bucket && bucket.assigned <= count) {
      running += bucket.running;
      idle += bucket.idle;
    }
  }
  const other = occupied - running - idle, free = slots - occupied - draining;
  return { running, idle, free, other, slots, occupied,
    label: `${running} Running · ${idle} Idle · ${free} Free` +
      (other ? ` · ${other} other occupied` : "") + (draining ? ` · ${draining} draining` : "") };
}
export function resourceLevels(worker: WorkerRecord) {
  const sample = worker.metrics?.latest;
  if (!sample) return { CPU: null, RAM: null, disk: null, low: false };
  const { cpu, memory, disk } = sample;
  const free = ratioPercent(disk.availableBytes, disk.totalBytes);
  return {
    CPU: ratioPercent(cpu.usageCores, cpu.capacityCores),
    RAM: ratioPercent(memory.usedBytes, memory.capacityBytes),
    disk: free,
    low: free !== null && free < 15 && worker.metrics.freshness === "fresh",
  };
}
export function silence(sample: Sample | undefined, now: number) {
  if (!sample?.last || sample.last.time > now) return;
  const ms = now - sample.last.time;
  const tone = ms > 600000 ? "stalled?" : ms > 180000 ? "quiet" : "active";
  const elapsed = age(ms);
  return { tone, elapsed, text: `${tone} ${elapsed}${tone === "active" ? " ago" : ` · last: ${sample.last.label}`}` };
}
export function pressure(rounds: readonly RoundSummary[] = []) {
  const read = rounds.at(-1)?.usage?.cacheReadTokens, prior = rounds.at(-2)?.usage?.cacheReadTokens;
  return read != null && prior != null && prior > 0 && read >= 2 * prior;
}
export function median(values: number[]) {
  if (!values.length) return;
  values.sort((a,b) => a-b);
  return (values[Math.floor((values.length-1)/2)] + values[Math.floor(values.length/2)]) / 2;
}
export type Estimate = { finish?: number; unlock?: number; hops: number; impact: number };
/** Durations, not deadlines. Assume one Round per waiting Task and no queue delay. Unknown branches stay unknown. */
export function estimates(tasks: readonly SnapshotTaskSummary[], observations: ReadonlyMap<string, Sample>, now: number) {
  const times = new Map<string, number[]>();
  const downstream = new Map<string, string[]>();
  for (const t of tasks) {
    const values = times.get(t.spaceId) ?? [];
    for (const r of observations.get(t.id)?.rounds ?? []) {
      if (r.endedAtMs && r.endedAtMs > r.startedAtMs && (r.reason === "closed" || r.reason === "idle")) values.push(r.endedAtMs - r.startedAtMs);
    }
    if (t.rounds.observed === 1 && t.rounds.settled === 1 && t.rounds.activeMs && !observations.get(t.id)?.rounds?.length) values.push(t.rounds.activeMs);
    times.set(t.spaceId, values);
    if (!isTaskTerminal(t)) for (const b of t.blockedBy) {
      const list = downstream.get(b.taskId) ?? [];
      list.push(t.id);
      downstream.set(b.taskId, list);
    }
  }
  const baselines = new Map(Array.from(times, ([id, values]) => [id, median(values)]));
  const lookup = new Map(tasks.map(t => [t.id, t]));
  const result = new Map<string, Estimate>();
  function visit(t: SnapshotTaskSummary): Estimate {
    const cached = result.get(t.id);
    if (cached) return cached;
    const entry: Estimate = { hops: 0, impact: 0 };
    result.set(t.id, entry);
    const seen = new Set([t.id]);
    for (const id of seen) for (const next of downstream.get(id) ?? []) seen.add(next);
    entry.impact = seen.size - 1;
    const base = baselines.get(t.spaceId);
    if (t.status === "running" && t.workerOnline) {
      const r = observations.get(t.id)?.rounds?.at(-1);
      const live = r && r.number === t.rounds.current && !r.endedAtMs ? r : null;
      const steps = live ?? (t.rounds.observed === 1 ? t.rounds : null);
      const elapsed = live ? now - live.startedAtMs : t.rounds.observed === 1 ? t.rounds.activeMs : 0;
      if (elapsed <= 0) return entry;
      const pace = steps && steps.completedSteps && steps.completedSteps < steps.knownSteps
        ? elapsed * (steps.knownSteps - steps.completedSteps) / steps.completedSteps : undefined;
      const history = base && base > elapsed ? base - elapsed : undefined;
      entry.finish = pace && history ? (pace * 2 + history) / 3 : pace ?? history;
    } else if (t.status === "held" && t.blockedBy.length) {
      let longest = 0;
      for (const b of t.blockedBy) {
        const parent = lookup.get(b.taskId);
        if (!parent) return entry;
        const estimate = visit(parent);
        if (!estimate.finish) return entry;
        if (estimate.finish > longest) { longest = estimate.finish; entry.hops = estimate.hops + 1; }
      }
      entry.unlock = longest;
      if (base) entry.finish = longest + base;
    } else if (t.status === "queued" || t.status === "starting") entry.finish = base;
    return entry;
  }
  tasks.forEach(visit);
  return result;
}

export function prKey(link: ClassifiedLink) {
  return link.key ?? link.url.toLowerCase();
}
export function pullRequests(facts: FactsMap, tasks: readonly SnapshotTaskSummary[]) {
  const byTask = new Map<string, string[]>();
  for (const t of tasks) {
    const f = facts.get(t.id);
    if (f && f.updatedAtMs >= t.updatedAtMs) byTask.set(t.id, [...new Set(f.links.filter(l => l.kind === "github_pr").map(prKey))]);
  }
  return byTask;
}
// The review cycle is a handoff, not every native execution Round. Bound it by
// confirmed changes requests, using the linked Task's Round only as provenance.
export function reviewStates(messages: readonly SpaceMessage[], prs: ReadonlyMap<string, string[]>, observations?: ReadonlyMap<string, Sample>) {
  const result = new Map<string, { label: string; changes: number; time: number; mergedAtMs?: number; sourceRound?: number }>();
  for (const m of messages) {
    const tag = /^\s*(?:@[\w:-]+[\s,]*)*\[(review-requested|changes-requested|approved|merged)\]/i.exec(m.markdown)?.[1].toLowerCase();
    if (!tag) continue;
    const keys = m.taskId ? prs.get(m.taskId) ?? [] : [];
    const explicit = [...new Set([...m.markdown.matchAll(/https?:\/\/github\.com\/([\w.-]+\/[\w.-]+\/pull\/\d+)\b/gi)].map(match => match[1].toLowerCase()))];
    const number = /#(\d+)\b/.exec(m.markdown)?.[1];
    const candidates = explicit.length ? explicit : number ? keys.filter(k => k.endsWith(`/${number}`)) : keys;
    if (candidates.length !== 1) continue;
    const key = candidates[0];
    const previous = result.get(key);
    // A repeated report must not move yesterday's merge into this visit window.
    if (previous?.mergedAtMs != null) continue;
    const sourceRound = m.taskId ? observations?.get(m.taskId)?.rounds?.find(r =>
      r.startedAtMs <= m.createdAtMs && (r.endedAtMs == null || r.endedAtMs >= m.createdAtMs))?.number : undefined;
    const changes = (previous?.changes ?? 0) + Number(tag === "changes-requested" && !previous?.label.endsWith("rework") && previous?.label !== "R3 cap");
    const label = tag === "review-requested" ? `R${changes + 1} reviewing` : tag === "changes-requested"
      ? changes >= 3 ? "R3 cap" : `R${changes} rework` : tag;
    result.set(key, { label, changes, time: m.createdAtMs, sourceRound, mergedAtMs: tag === "merged" ? m.createdAtMs : undefined });
  }
  return result;
}
