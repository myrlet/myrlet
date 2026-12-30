import type { HubClient } from "../api/client";
import type { SnapshotTaskSummary, TaskRecord } from "../api/types";
import { cardFacts, cardRound, cardRoundNumber, type CardRound } from "../model/triage";
import { readCachedTaskRound, roundGeneration } from "./taskEntityCache";
import { sameJson } from "./sameJson";

type CardFacts = ReturnType<typeof cardFacts>;
export type CardFactsMap = ReadonlyMap<string, CardFacts | null>;
export type CardRoundsMap = ReadonlyMap<string, CardRound>;
type Demand = { version: number; generation: number; round: number | null; settled: boolean; needsTask: boolean };
const MAX_READS = 3;

/** One workspace client owns its reads. Reconcile demand by id, independently of Snapshot identity. */
export function createCardFactReads(client: HubClient, publish: (facts: CardFactsMap, rounds: CardRoundsMap) => void) {
  const cache = new Map<string, CardFacts | null>();
  const rounds = new Map<string, CardRound>();
  const generations = new Map<string, number>();
  // A revision fences replies that started before a link was added or removed.
  const invalidated = new Map<string, symbol>();
  const active = new Map<string, AbortController>();
  const pending = new Set<string>();
  const wanted = new Map<string, Demand>();
  let lastSelected: TaskRecord | null = null;
  let frame: number | undefined;

  function changed() {
    if (frame !== undefined) return;
    frame = requestAnimationFrame(() => {
      frame = undefined;
      publish(new Map(cache), new Map(rounds));
    });
  }

  function invalidate(taskId: string | null) {
    const ids = taskId === null ? new Set([...cache.keys(), ...active.keys()]) : [taskId];
    for (const id of ids) {
      if (cache.has(id) || active.has(id)) invalidated.set(id, Symbol());
    }
  }

  function store(record: TaskRecord) {
    invalidated.delete(record.id);
    const facts = cardFacts(record);
    if (sameJson(cache.get(record.id), facts)) return;
    cache.set(record.id, facts);
    changed();
  }

  async function read(id: string, { version, generation, round, settled }: Demand, controller: AbortController) {
    const current = () => active.get(id) === controller && !controller.signal.aborted;
    const demand = wanted.get(id);
    const revision = invalidated.get(id);
    const jobs: Promise<void>[] = [];

    if (round !== null) {
      jobs.push((async () => {
        try {
          const detail = await readCachedTaskRound(client, id, round, controller.signal, version);
          const latest = wanted.get(id);
          if (current() && latest?.version === version && latest.round === round && latest.settled === settled &&
              generation === roundGeneration(client, id) &&
              detail.taskId === id && detail.number === round && (detail.endedAtMs !== null) === settled) {
            generations.set(id, generation);
            rounds.set(id, cardRound(detail, version));
            changed();
          }
        } catch {
          // Missing progress does not prevent reading the Task's independent Deliverable.
        }
      })());
    }

    if (current() && demand?.needsTask && demand.version === version) {
      jobs.push((async () => {
        // Yield one microtask so a synchronous reader handoff can satisfy needsTask
        // without issuing a redundant getTask while still running in parallel with round I/O.
        if (round !== null) await Promise.resolve();
        const latestBefore = wanted.get(id);
        if (!current() || !latestBefore?.needsTask || latestBefore.version !== version) return;
        try {
          const response = await client.getTask(id, controller.signal);
          const latest = wanted.get(id);
          if (current() && latest?.needsTask && revision === invalidated.get(id) &&
              "task" in response && response.task.id === id && response.task.updatedAtMs >= latest.version) {
            store(response.task);
          }
        } catch {
          if (current() && !cache.has(id)) {
            cache.set(id, null);
            changed();
          }
        }
      })());
    }

    await Promise.allSettled(jobs);
    if (active.get(id) !== controller) return;
    active.delete(id);
    const latest = wanted.get(id);
    const changedDuringRead = invalidated.has(id) && revision !== invalidated.get(id);
    if (latest && (controller.signal.aborted || latest.version > version || changedDuringRead ||
        (latest.round !== null && (latest.round !== round || latest.settled !== settled || latest.generation !== generation)))) {
      pending.add(id);
    }
    pump();
  }

  function pump() {
    for (const id of pending) {
      if (active.size >= MAX_READS) break;
      pending.delete(id);
      const demand = wanted.get(id);
      if (demand === undefined || active.has(id)) continue;
      const controller = new AbortController();
      active.set(id, controller);
      void read(id, demand, controller);
    }
  }

  function update(
    tasks: readonly SnapshotTaskSummary[],
    visible: ReadonlySet<string>,
    readingId: string | undefined,
    selected: TaskRecord | null,
    tree: readonly TaskRecord[],
    expanded?: ReadonlySet<string>,
  ) {
    const byId = new Map<string, SnapshotTaskSummary | TaskRecord>(tasks.map(task => [task.id, task]));
    if (selected && selected.id === readingId && selected.updatedAtMs >= (byId.get(selected.id)?.updatedAtMs ?? -1)) {
      byId.set(selected.id, selected);
    }
    for (const [id, plan] of rounds) {
      const task = byId.get(id);
      if (!task || cardRoundNumber(task, true) !== plan.number || (task.status === "idle") !== !!plan.settled ||
          task.updatedAtMs !== plan.updatedAtMs || generations.get(id) !== roundGeneration(client, id)) {
        rounds.delete(id);
        generations.delete(id);
        changed();
      }
    }
    for (const id of invalidated.keys()) if (!byId.has(id)) invalidated.delete(id);
    for (const id of cache.keys()) {
      if (!byId.has(id)) {
        cache.delete(id);
        changed();
      }
    }
    // Reuse the authoritative record and bounded tree already requested by the workbench.
    for (const record of tree) {
      if (record.id === selected?.id || !byId.has(record.id) || invalidated.has(record.id)) continue;
      if (record.updatedAtMs > (cache.get(record.id)?.updatedAtMs ?? -1)) store(record);
    }
    if (
      selected &&
      selected !== lastSelected &&
      byId.has(selected.id) &&
      selected.updatedAtMs >= (cache.get(selected.id)?.updatedAtMs ?? -1)
    ) {
      store(selected);
    }
    lastSelected = selected;
    wanted.clear();
    pending.clear();
    // The open task can be outside the viewport (list, history or relation).
    // Reuse its card read even while its separate task record is being fetched.
    const demand = readingId ? new Set([readingId, ...visible]) : visible;
    for (const id of demand) {
      const task = byId.get(id);
      if (!task) continue;
      // An open Idle task needs its own last plan even at normal canvas zoom.
      const idlePlan = id === readingId && task.status === "idle" && task.rounds.knownSteps > 0;
      const round = rounds.has(id) ? null : cardRoundNumber(task, idlePlan || expanded?.has(id));
      const needsTask = id !== readingId && (invalidated.has(id) || (cache.get(id)?.updatedAtMs ?? -1) < task.updatedAtMs);
      if (round === null && !needsTask) continue;
      wanted.set(id, { version: task.updatedAtMs, generation: roundGeneration(client, id), round, settled: task.status === "idle", needsTask });
      if (!active.has(id)) pending.add(id);
    }
    for (const [id, controller] of active) {
      if (!wanted.has(id)) controller.abort();
    }
    pump();
  }

  function dispose() {
    if (frame !== undefined) cancelAnimationFrame(frame);
    frame = undefined;
    pending.clear();
    wanted.clear();
    for (const controller of active.values()) controller.abort();
    active.clear();
    lastSelected = null;
    cache.clear();
    invalidated.clear();
    rounds.clear();
    generations.clear();
  }
  return { update, invalidate, dispose };
}
