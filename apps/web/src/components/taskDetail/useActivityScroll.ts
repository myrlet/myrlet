import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { TaskActivityState } from "../../state/useTaskActivity";
import { useActivityUiCache } from "../../state/ActivityUiCacheContext";

// On narrow screens the context and reader share a single vertical scrollport.
function scrollport(controls: HTMLElement | null) {
  const reader = controls?.closest<HTMLElement>(".detail-body");
  if (!reader) return null;
  return getComputedStyle(reader).overflowY === "visible"
    ? (reader.closest<HTMLElement>(".bench-split") ?? reader)
    : reader;
}

/** Keep page fetching independent from the operator's decision to follow the tail. */
export function useActivityScroll(taskId: string, activity: TaskActivityState, focusSeq: number | null) {
  const cache = useActivityUiCache();
  const controlsRef = useRef<HTMLDivElement>(null);
  const listRef = useRef<HTMLUListElement>(null);
  const sentinelRef = useRef<HTMLDivElement>(null);
  const initialScroll = useRef(cache.read(taskId)?.scrollTop);
  const isAtBottom = useRef(focusSeq === null && initialScroll.current == null);
  const [jumpToLatest, setJumpToLatest] = useState(isAtBottom.current);
  const [followLive, setFollowLive] = useState(false);
  const [offscreenNewCount, setOffscreenNewCount] = useState(0);
  const [freshSeqs, setFreshSeqs] = useState<ReadonlySet<number>>(() => new Set());
  const seenMax = useRef<number | null>(null);
  const hasItems = activity.items.length > 0;
  const lastSeq = activity.items.at(-1)?.seq;

  const pauseFollow = useCallback(() => {
    isAtBottom.current = false;
    setFollowLive(false);
  }, []);

  useLayoutEffect(() => {
    const controls = controlsRef.current;
    if (!hasItems || !controls) return;
    const reader = controls.closest<HTMLElement>(".detail-body");
    const split = controls.closest<HTMLElement>(".bench-split");
    const port = scrollport(controls);
    if (port && focusSeq === null && initialScroll.current != null) {
      port.scrollTop = initialScroll.current;
      initialScroll.current = undefined;
    }
    const onScroll = (event: Event) => {
      const container = event.currentTarget as HTMLElement;
      const state = cache.read(taskId);
      if (state) cache.write(taskId, { ...state, scrollTop: container.scrollTop });
      isAtBottom.current = container.scrollHeight - container.scrollTop - container.clientHeight <= 80;
      if (isAtBottom.current) setOffscreenNewCount(0);
      else setFollowLive(false);
    };
    reader?.addEventListener("scroll", onScroll, { passive: true });
    split?.addEventListener("scroll", onScroll, { passive: true });
    return () => {
      reader?.removeEventListener("scroll", onScroll);
      split?.removeEventListener("scroll", onScroll);
    };
  }, [cache, focusSeq, hasItems, taskId]);

  useEffect(() => {
    if (lastSeq == null) return;
    const previous = seenMax.current;
    if (previous !== null && lastSeq <= previous) return;
    seenMax.current = lastSeq;
    if (previous === null) return;
    const incoming = activity.items.filter((item) => item.seq > previous).map((item) => item.seq);
    setFreshSeqs(new Set(incoming));
    if (!isAtBottom.current || (!jumpToLatest && !followLive)) {
      setOffscreenNewCount((count) => count + incoming.length);
    }
  }, [activity.items, followLive, jumpToLatest, lastSeq]);

  useEffect(() => {
    if (!freshSeqs.size) return;
    const timer = window.setTimeout(() => setFreshSeqs(new Set()), 1400);
    return () => window.clearTimeout(timer);
  }, [freshSeqs]);

  const scrollToBottom = useCallback(() => {
    const port = scrollport(controlsRef.current);
    port?.scrollTo?.({ top: port.scrollHeight, behavior: "auto" });
    setOffscreenNewCount(0);
  }, []);

  const { hasMore, loading, loadingMore, awaitingFirstPage, error, loadMore } = activity;
  useEffect(() => {
    if ((!jumpToLatest && !followLive) || loading || loadingMore || awaitingFirstPage) return;
    if (error !== null || !hasItems) {
      setJumpToLatest(false);
      return;
    }
    if (hasMore) {
      void loadMore();
      return;
    }
    const frame = requestAnimationFrame(() => {
      // An intervening scroll wins even when the last page has already committed.
      if (isAtBottom.current) scrollToBottom();
      setJumpToLatest(false);
    });
    return () => cancelAnimationFrame(frame);
  }, [
    jumpToLatest,
    followLive,
    hasItems,
    lastSeq,
    hasMore,
    loading,
    loadingMore,
    awaitingFirstPage,
    error,
    loadMore,
    scrollToBottom,
  ]);

  useEffect(() => {
    const sentinel = sentinelRef.current;
    if (
      !sentinel ||
      jumpToLatest ||
      followLive ||
      !hasMore ||
      loading ||
      loadingMore ||
      error !== null ||
      typeof IntersectionObserver === "undefined"
    )
      return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) void loadMore();
      },
      { rootMargin: "240px 0px" },
    );
    observer.observe(sentinel);
    return () => observer.disconnect();
  }, [jumpToLatest, followLive, hasMore, loading, loadingMore, error, loadMore]);

  function goToTop() {
    pauseFollow();
    const port = scrollport(controlsRef.current);
    if (!port) return;
    const reader = controlsRef.current?.closest<HTMLElement>(".detail-body");
    const top =
      reader && reader !== port
        ? port.scrollTop + reader.getBoundingClientRect().top - port.getBoundingClientRect().top
        : 0;
    port.scrollTo({ top, behavior: "auto" });
  }
  function goToBottom() {
    isAtBottom.current = true;
    scrollToBottom();
    if (hasMore) setJumpToLatest(true);
  }
  function toggleFollow() {
    if (!followLive) goToBottom();
    setFollowLive(!followLive);
  }
  return {
    listRef,
    controlsRef,
    sentinelRef,
    jumpToLatest,
    followLive,
    freshSeqs,
    offscreenNewCount,
    goToTop,
    goToBottom,
    toggleFollow,
    pauseFollow,
  };
}
