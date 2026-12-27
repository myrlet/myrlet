import { type RefObject, useCallback, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { HubClient } from "../api/client";
import type { SnapshotTaskSummary, TaskRecord } from "../api/types";
import { createCardFactReads, type CardFactsMap, type CardRoundsMap } from "./cardFactReads";

const EMPTY: CardFactsMap = new Map();
const NO_ROUNDS: CardRoundsMap = new Map();

function sameIds(a: ReadonlySet<string>, b: ReadonlySet<string>) {
  if (a.size !== b.size) return false;
  for (const id of a) if (!b.has(id)) return false;
  return true;
}

/** A single observer covers the transformed canvas, worker lanes and compact rows. */
function useVisibleCards() {
  const elements = useRef(new Map<HTMLElement, boolean>());
  const observer = useRef<IntersectionObserver | null>(null);
  const [cards, setCards] = useState(() => ({ ids: new Set<string>(), expanded: new Set<string>() }));
  const frame = useRef<number | undefined>(undefined);
  const refresh = useCallback(() => {
    if (frame.current !== undefined) return;
    frame.current = requestAnimationFrame(() => {
      frame.current = undefined;
      const ids = new Set<string>();
      const expanded = new Set<string>();
      for (const [element, visible] of elements.current) {
        if (!visible || !element.dataset.taskId) continue;
        ids.add(element.dataset.taskId);
        if (element.dataset.density === "expanded" && !element.inert) expanded.add(element.dataset.taskId);
      }
      setCards(previous => sameIds(previous.ids, ids) && sameIds(previous.expanded, expanded)
        ? previous : { ids, expanded });
    });
  }, []);
  const observeCard = useCallback(
    (node: HTMLElement | null) => {
      if (!node) return;
      const fallback = typeof IntersectionObserver === "undefined";
      elements.current.set(node, fallback);
      if (fallback) refresh();
      else {
        observer.current ??= new IntersectionObserver((entries, source) => {
          if (observer.current !== source) return;
          for (const entry of entries) {
            const element = entry.target as HTMLElement;
            if (elements.current.has(element)) elements.current.set(element, entry.isIntersecting);
          }
          refresh();
        });
        observer.current.observe(node);
      }
      return () => {
        observer.current?.unobserve(node);
        const wasVisible = elements.current.get(node);
        elements.current.delete(node);
        if (wasVisible) refresh();
      };
    },
    [refresh],
  );
  useLayoutEffect(
    () => () => {
      observer.current?.disconnect();
      observer.current = null;
      if (frame.current !== undefined) cancelAnimationFrame(frame.current);
      frame.current = undefined;
      elements.current.clear();
    },
    [],
  );
  return { cards, observeCard };
}

export type CardInvalidationRef = RefObject<((taskId: string | null) => void) | null>;

export function useCardFactReads(
  client: HubClient | null,
  tasks: readonly SnapshotTaskSummary[],
  readingId: string | undefined,
  selected: TaskRecord | null,
  tree: readonly TaskRecord[],
  invalidateCardsRef?: CardInvalidationRef,
  chatSpace?: string,
) {
  const { cards, observeCard } = useVisibleCards();
  const [loaded, setLoaded] = useState<{ client: HubClient; facts: CardFactsMap; rounds: CardRoundsMap }>();
  const reads = useMemo(
    () => client && createCardFactReads(client, (facts, rounds) => setLoaded({ client, facts, rounds })),
    [client],
  );
  const [revision, setRevision] = useState(0);
  useLayoutEffect(() => () => reads?.dispose(), [reads]);
  useLayoutEffect(() => {
    if (!invalidateCardsRef || !reads) return;
    let frame: number | undefined;
    invalidateCardsRef.current = (id) => {
      reads.invalidate(id);
      if (frame !== undefined) return;
      frame = requestAnimationFrame(() => {
        frame = undefined;
        setRevision(current => current + 1);
      });
    };
    return () => {
      if (frame !== undefined) cancelAnimationFrame(frame);
      invalidateCardsRef.current = null;
    };
  }, [reads, invalidateCardsRef]);
  // Viewport changes don't change the out-of-view failure/PR sample.
  const recentFinished = useMemo(() => tasks.filter(t => t.status === "finished" && !t.archivedAtMs)
    .sort((a, b) => b.updatedAtMs - a.updatedAtMs).slice(0, 12), [tasks]);
  useLayoutEffect(() => {
    // SnapshotTaskSummary in #404 omits handles. Share the bounded card queue with Chat.
    const demand = new Set(cards.ids);
    for (const t of recentFinished) demand.add(t.id);
    if (chatSpace) for (const task of tasks) {
      if (task.spaceId === chatSpace && task.status !== "finished" &&
          task.status !== "cancelled" && task.handle === undefined) demand.add(task.id);
    }
    reads?.update(tasks, demand, readingId, selected, tree, cards.expanded);
  }, [reads, tasks, cards, readingId, selected, tree, revision, chatSpace, recentFinished]);
  return {
    observeCard,
    factsById: loaded?.client === client ? loaded.facts : EMPTY,
    roundsById: loaded?.client === client ? loaded.rounds : NO_ROUNDS,
  };
}
