import { type RefObject, useCallback, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { HubClient } from "../api/client";
import type { SnapshotTaskSummary, TaskRecord } from "../api/types";
import { createCardFactReads, type CardFactsMap, type CardRoundsMap } from "./cardFactReads";

const EMPTY: CardFactsMap = new Map();
const NO_ROUNDS: CardRoundsMap = new Map();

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
      setCards({ ids, expanded });
    });
  }, []);
  const observeCard = useCallback(
    (node: HTMLElement | null) => {
      if (!node) return;
      const fallback = typeof IntersectionObserver === "undefined";
      elements.current.set(node, fallback);
      if (fallback) refresh();
      else {
        observer.current ??= new IntersectionObserver((entries) => {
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
  useLayoutEffect(() => {
    reads?.update(tasks, cards.ids, readingId, selected, tree, cards.expanded);
  }, [reads, tasks, cards, readingId, selected, tree, revision]);
  return {
    observeCard,
    factsById: loaded?.client === client ? loaded.facts : EMPTY,
    roundsById: loaded?.client === client ? loaded.rounds : NO_ROUNDS,
  };
}
