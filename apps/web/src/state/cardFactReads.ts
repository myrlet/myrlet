import type { HubClient } from "../api/client";
import type { SnapshotTaskSummary, TaskRecord } from "../api/types";
import { hasResult } from "../model/taskResult";
import { cardFacts, cardRound, cardRoundNumber, outputLinks, type CardRound } from "../model/triage";

type CardFacts = ReturnType<typeof cardFacts> & {
  pendingReference?: number;
  checkedReference?: number;
};
export type CardFactsMap = ReadonlyMap<string, CardFacts | null>;
export type CardRoundsMap = ReadonlyMap<string, CardRound>;
type Demand = { version: number; round: number | null; needsTask: boolean };
const MAX_READS = 3;

/** One workspace client owns its reads. Reconcile demand by id, independently of Snapshot identity. */
export function createCardFactReads(client: HubClient, publish: (facts: CardFactsMap, rounds: CardRoundsMap) => void) {
  const cache = new Map<string, CardFacts | null>();
  const rounds = new Map<string, CardRound>();
  const reports = new Map<string, { sha: string; urls: string[] }>();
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
    const { id, deliverable: { result } } = record;
    invalidated.delete(id);
    const facts: CardFacts = cardFacts(record);
    const { settled, observed, current } = record.rounds;
    // A reply can mention a PR without publishing a Task Result. Only consider
    // the latest settled reply, never scan Activity or walk the Round history.
    if (record.kind === "execution" && !hasResult(record) && !facts.links.some(link => link.kind === "github_pr") &&
        current == null && settled > 0 && settled === observed) {
      const prior = cache.get(id);
      if (prior?.checkedReference === settled) {
        facts.checkedReference = settled;
        facts.links.push(...prior.links.filter(link => link.mentionedInRound === settled));
      } else facts.pendingReference = settled;
    }
    const previous = reports.get(id);
    if (result && previous?.sha === result.sha256) {
      facts.links = outputLinks(facts.links, previous.urls);
    } else {
      reports.delete(id);
      if (result && /github\.com\//i.test(result.markdown)) {
        void import("../model/resultLinks").then(({ resultLinks }) => {
          if (cache.get(id) !== facts) return;
          const urls = resultLinks(result.markdown);
          reports.set(id, { sha: result.sha256, urls });
          cache.set(id, { ...facts, links: outputLinks(facts.links, urls) });
          changed();
        }).catch(() => { /* Registered links remain available without the Markdown chunk. */ });
      }
    }
    cache.set(id, facts);
    changed();
  }

  async function read(id: string, { version, round }: Demand, controller: AbortController) {
    const current = () => active.get(id) === controller && !controller.signal.aborted;
    if (round !== null) {
      try {
        const detail = await client.getTaskRound(id, round, controller.signal);
        if (current() && wanted.get(id)?.version === version && detail.taskId === id &&
            detail.number === round && detail.endedAtMs === null) {
          rounds.set(id, cardRound(detail, version));
          changed();
        }
      } catch {
        // Missing progress does not prevent reading the Task's independent Deliverable.
      }
    }
    // Publish progress first. The same queue slot and abort signal cover both reads.
    const demand = wanted.get(id);
    const revision = invalidated.get(id);
    if (current() && demand?.needsTask && demand.version === version) {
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
    }
    // Queue a supplementary read behind the initial Task and progress reads.
    const facts = cache.get(id);
    const reference = facts?.pendingReference;
    const needsReference = facts && reference != null && facts.updatedAtMs >= version && current() &&
      !invalidated.has(id) && wanted.get(id)?.version === version;
    if (needsReference && !demand?.needsTask) {
      try {
        const detail = await client.getTaskRound(id, reference, controller.signal);
        if (detail.taskId === id && detail.number === reference && detail.endedAtMs !== null && current()) {
          const text = detail.result;
          const urls = text && /github\.com\//i.test(text) ? (await import("../model/resultLinks")).resultLinks(text) : [];
          const latest = cache.get(id);
          if (current() && latest?.pendingReference === reference && !invalidated.has(id) && wanted.get(id)?.version === version) {
            const mentions = outputLinks([], urls).filter(link => link.kind === "github_pr")
              .map(link => ({ ...link, mentionedInRound: reference }));
            cache.set(id, { ...latest, links: [...latest.links, ...mentions], pendingReference: undefined, checkedReference: reference });
            if (mentions.length) changed();
          }
        }
      } catch {
        // Keep registered outputs usable. Retry on the next demand update.
      }
    }
    if (active.get(id) !== controller) return;
    active.delete(id);
    const latest = wanted.get(id);
    const changedDuringRead = invalidated.has(id) && revision !== invalidated.get(id);
    if (latest && needsReference && demand?.needsTask) {
      wanted.set(id, { version, round: null, needsTask: false });
      pending.add(id);
    } else if (latest && (controller.signal.aborted || latest.version > version || changedDuringRead ||
        (latest.round !== null && latest.round !== round))) {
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
  ) {
    const byId = new Map<string, SnapshotTaskSummary | TaskRecord>(tasks.map(task => [task.id, task]));
    if (selected && selected.id === readingId && selected.updatedAtMs >= (byId.get(selected.id)?.updatedAtMs ?? -1)) {
      byId.set(selected.id, selected);
    }
    for (const [id, plan] of rounds) {
      const task = byId.get(id);
      if (task?.status !== "running" || task.rounds.current !== plan.number || task.updatedAtMs !== plan.updatedAtMs) {
        rounds.delete(id);
        changed();
      }
    }
    for (const id of invalidated.keys()) if (!byId.has(id)) invalidated.delete(id);
    for (const id of cache.keys()) {
      if (!byId.has(id)) {
        cache.delete(id);
        reports.delete(id);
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
      const round = rounds.has(id) ? null : cardRoundNumber(task);
      const needsTask = id !== readingId && (invalidated.has(id) || (cache.get(id)?.updatedAtMs ?? -1) < task.updatedAtMs);
      if (round === null && !needsTask && !cache.get(id)?.pendingReference) continue;
      wanted.set(id, { version: task.updatedAtMs, round, needsTask });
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
    reports.clear();
    invalidated.clear();
    rounds.clear();
  }
  return { update, invalidate, dispose };
}
