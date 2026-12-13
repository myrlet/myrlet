import type { HubClient } from "../api/client";
import type { SnapshotTaskSummary, TaskRecord } from "../api/types";
import { cardFacts } from "../model/triage";

type CardFacts = ReturnType<typeof cardFacts>;
export type CardFactsMap = ReadonlyMap<string, CardFacts | null>;
const MAX_READS = 3;

/** One workspace client owns its reads. Reconcile demand by id, independently of Snapshot identity. */
export function createCardFactReads(client: HubClient, publish: (facts: CardFactsMap) => void) {
  const cache = new Map<string, CardFacts | null>();
  const active = new Map<string, AbortController>();
  const pending = new Set<string>();
  const wanted = new Map<string, number>();
  let lastSelected: TaskRecord | null = null;
  let frame: number | undefined;

  function changed() {
    if (frame !== undefined) return;
    frame = requestAnimationFrame(() => {
      frame = undefined;
      publish(new Map(cache));
    });
  }

  function store(record: TaskRecord) {
    cache.set(record.id, cardFacts(record));
    changed();
  }

  async function read(id: string, version: number, controller: AbortController) {
    let record: TaskRecord | null = null;
    try {
      const response = await client.getTask(id, controller.signal);
      if ("task" in response && response.task.id === id) record = response.task;
    } catch {
      // Summary fields remain usable. Retry failed supplements on a subsequent refresh.
    }
    if (active.get(id) !== controller) return;
    active.delete(id);
    const latest = wanted.get(id);
    if (latest !== undefined) {
      if (controller.signal.aborted) {
        // The same card re-entered the viewport before cancellation settled.
        pending.add(id);
      } else if (record && record.updatedAtMs >= latest) {
        store(record);
      } else if (latest > version) {
        // Coalesce Snapshot changes during this read into a single trailing read.
        pending.add(id);
      } else if (!cache.has(id)) {
        cache.set(id, null);
        changed();
      }
    }
    pump();
  }

  function pump() {
    for (const id of pending) {
      if (active.size >= MAX_READS) break;
      pending.delete(id);
      const version = wanted.get(id);
      if (version === undefined || active.has(id)) continue;
      const controller = new AbortController();
      active.set(id, controller);
      void read(id, version, controller);
    }
  }

  function update(
    tasks: readonly SnapshotTaskSummary[],
    visible: ReadonlySet<string>,
    readingId: string | undefined,
    selected: TaskRecord | null,
    tree: readonly TaskRecord[],
  ) {
    const versions = new Map(tasks.map((task) => [task.id, task.updatedAtMs]));
    for (const id of cache.keys()) {
      if (!versions.has(id)) {
        cache.delete(id);
        changed();
      }
    }
    // Reuse the authoritative record and bounded tree already requested by the workbench.
    for (const record of tree) {
      if (record.id === selected?.id || !versions.has(record.id)) continue;
      if (record.updatedAtMs > (cache.get(record.id)?.updatedAtMs ?? -1)) store(record);
    }
    if (
      selected &&
      selected !== lastSelected &&
      versions.has(selected.id) &&
      selected.updatedAtMs >= (cache.get(selected.id)?.updatedAtMs ?? -1)
    ) {
      store(selected);
    }
    lastSelected = selected;
    wanted.clear();
    pending.clear();
    for (const id of visible) {
      const version = versions.get(id);
      if (id === readingId || version === undefined || (cache.get(id)?.updatedAtMs ?? -1) >= version) continue;
      wanted.set(id, version);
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
  }
  return { update, dispose };
}
