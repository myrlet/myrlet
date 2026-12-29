import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { RefObject } from "react";
import { searchChatHits, type ChatRow } from "./chatModel";

/**
 * Loaded-message search state for Space Chat: matching, the active hit,
 * cycling, focus and keeping the reading position still while results arrive.
 */
export function useChatSearch(visible: readonly ChatRow[], initial?: { query: string | null; activeHit?: string }) {
  const [query, setQuery] = useState<string | null>(initial?.query ?? null);
  const searching = query !== null;
  const term = query?.trim().toLowerCase();
  const hits = useMemo(() => searchChatHits(visible, term), [visible, term]);
  const [hitId, setHitId] = useState(initial?.activeHit);
  const hitIndex = Math.max(0, hits.findIndex(({ msg }) => msg.id === hitId));
  const activeHit = hits[hitIndex]?.msg.id;
  const hit = useRef<HTMLElement>(null);
  const seek = useRef(false);
  const searchButton = useRef<HTMLButtonElement>(null);
  const searchInput = useRef<HTMLInputElement>(null);

  useLayoutEffect(() => {
    if (searching) searchInput.current?.focus({ preventScroll: true });
  }, [searching]);
  useLayoutEffect(() => {
    // A new match arriving during search must not move the reading position.
    if (activeHit) setHitId(activeHit);
    if (seek.current) hit.current?.scrollIntoView?.({ block: "center" });
    seek.current = false;
  }, [activeHit, query]);

  function openSearch() {
    seek.current = true;
    setHitId(undefined);
    setQuery("");
  }
  function closeSearch() {
    setQuery(null);
    setHitId(undefined);
    searchButton.current?.focus({ preventScroll: true });
  }
  function moveHit(step: number) {
    if (hits.length < 2) return;
    seek.current = true;
    setHitId(hits[(hitIndex + step + hits.length) % hits.length].msg.id);
  }
  function changeQuery(next: string) {
    seek.current = true;
    setHitId(undefined);
    setQuery(next);
  }
  return {
    query, searching, term, hits, hitIndex, activeHit, hit,
    searchButton, searchInput, openSearch, closeSearch, moveHit, changeQuery,
  };
}

/** Observe the log end so the feed can follow new messages or hold a manual position. */
export function useChatAutoScroll(
  log: RefObject<HTMLDivElement | null>,
  searching: boolean,
  visible: readonly ChatRow[],
  filter: string,
  participant: string | null,
  follow: RefObject<boolean>,
) {
  const tail = useRef<string | undefined>(undefined);
  const [pending, setPending] = useState(0);
  const savedScroll = useRef<number | null>(null);
  const filterKeyRef = useRef(`${filter}|${participant ?? ""}`);

  useLayoutEffect(() => {
    const node = log.current;
    if (!node) return;
    if (searching) return;
    if (savedScroll.current !== null) {
      if (!follow.current) node.scrollTop = savedScroll.current;
      savedScroll.current = null;
    }
    const nextFilterKey = `${filter}|${participant ?? ""}`;
    const nextTail = visible.at(-1)?.msg.id;
    const previousTail = tail.current;
    const filterChanged = filterKeyRef.current !== nextFilterKey;
    filterKeyRef.current = nextFilterKey;
    const advanced = !filterChanged && !!nextTail && !!previousTail && nextTail !== previousTail;
    if (advanced && !follow.current) {
      const previousIndex = visible.findIndex(item => item.msg.id === previousTail);
      const arrived = previousIndex >= 0 ? visible.length - previousIndex - 1 : 1;
      setPending(count => count + Math.max(1, arrived));
    } else if (filterChanged) {
      setPending(0);
    }
    tail.current = nextTail;
    const scroll = () => { if (follow.current) node.scrollTop = node.scrollHeight; };
    scroll();
    if (follow.current) setPending(0);
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(scroll);
    observer.observe(node.firstElementChild!);
    return () => observer.disconnect();
  }, [visible, filter, participant, searching]);

  return {
    pending,
    resetPending: () => setPending(0),
    savedScroll,
  };
}

/** Persist the composer draft per Space across drawer remounts. */
export function useChatDraft(spaceId: string | undefined, draftBySpace: Map<string, string>) {
  const [draft, setDraftState] = useState(() => (spaceId ? draftBySpace.get(spaceId) ?? "" : ""));
  const setDraft = (next: string | ((current: string) => string)) => {
    setDraftState(current => {
      const value = typeof next === "function" ? next(current) : next;
      if (spaceId) {
        if (value) draftBySpace.set(spaceId, value);
        else draftBySpace.delete(spaceId);
      }
      return value;
    });
  };
  useEffect(() => {
    setDraftState(spaceId ? draftBySpace.get(spaceId) ?? "" : "");
  }, [spaceId]);
  return [draft, setDraft] as const;
}
