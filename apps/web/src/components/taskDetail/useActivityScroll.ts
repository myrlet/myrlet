import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import type { ActivityFilter } from "../../model/activityFilters";
import type { TaskActivityState } from "../../state/useTaskActivity";
import type { ActivityPosition, ActivityUiCache } from "../../state/activityUiCache";
import { activityEdge, boundaryRow } from "./useActivityViewport";
import { matchesFilter, matchesSearch } from "./activityFacts";

// On narrow screens the context and reader share a single vertical scrollport.
function scrollport(controls: HTMLElement | null) {
  const reader = controls?.closest<HTMLElement>(".detail-body");
  if (!reader) return null;
  return getComputedStyle(reader).overflowY === "visible"
    ? (reader.closest<HTMLElement>(".bench-split") ?? reader)
    : reader;
}

function atEnd(port: HTMLElement) {
  return port.clientHeight > 0 && port.scrollHeight - port.scrollTop - port.clientHeight <= 2;
}

function capturePosition(port: HTMLElement, controls: HTMLElement, list: HTMLElement | null): ActivityPosition {
  const reader = controls.closest<HTMLElement>(".detail-body");
  if (!reader) return port.scrollTop;
  const distance = reader === port ? port.scrollTop : port.getBoundingClientRect().top - reader.getBoundingClientRect().top;
  if (distance < -1) return port.scrollTop;
  if (!list || distance <= 1) return "top";
  // With a scrolling toolbar, preserve the visible portion of it as well.
  const edge = controls.hasAttribute("data-flow") ? port.getBoundingClientRect().top : activityEdge(port, controls);
  const row = boundaryRow(list.children, edge, true);
  const seq = row?.getAttribute("data-seq") ?? row?.querySelector("[data-seq]")?.getAttribute("data-seq");
  if (!row || seq == null) return port.scrollTop;
  return { seq: Number(seq), offset: row.getBoundingClientRect().top - edge, top: port.scrollTop };
}

function restorePosition(port: HTMLElement, controls: HTMLElement, list: HTMLElement | null, position: ActivityPosition) {
  const reader = controls.closest<HTMLElement>(".detail-body");
  if (position === "end") port.scrollTop = port.scrollHeight;
  else if (position === "top") {
    port.scrollTop = reader && reader !== port
      ? port.scrollTop + reader.getBoundingClientRect().top - port.getBoundingClientRect().top : 0;
  } else if (typeof position === "number") port.scrollTop = position;
  else {
    const item = list?.querySelector<HTMLElement>(`[data-seq="${position.seq}"]`);
    const row = item?.closest(".activity-round:not([open])")?.parentElement ??
      item?.closest(".activity-disclosure:not([open])")?.parentElement ?? item;
    if (!row) {
      port.scrollTop = position.top;
      return;
    }
    const rect = row.getBoundingClientRect();
    const edge = port.getBoundingClientRect().top +
      (controls.hasAttribute("data-flow") ? 0 : controls.getBoundingClientRect().height);
    port.scrollTop += rect.top - edge - Math.max(position.offset, 1 - rect.height);
  }
}

/** The live end is a position, not a one-shot scroll to a cached pixel offset. */
export function useActivityScroll(
  viewKey: string, activity: TaskActivityState, focusSeq: number | null, cache: ActivityUiCache,
  filter: ActivityFilter, query: string, embedded: boolean,
) {
  const controlsRef = useRef<HTMLDivElement>(null);
  const listRef = useRef<HTMLUListElement>(null);
  const sentinelRef = useRef<HTMLDivElement>(null);
  // A selected Round starts at its log, below the context in the shared scrollport.
  const initialScroll = useRef<ActivityPosition | undefined>(embedded ? "top" : cache.read(viewKey)?.position);
  const pinned = useRef(!embedded && focusSeq === null && (initialScroll.current == null || initialScroll.current === "end"));
  const [following, setFollowing] = useState(pinned.current);
  const [offscreenNewCount, setOffscreenNewCount] = useState(0);
  const seenMax = useRef<number | null>(null);
  const jumpTarget = useRef<HTMLElement | null>(null);
  const hasItems = activity.items.length > 0;
  const lastSeq = activity.items.at(-1)?.seq;

  const follow = useCallback((next: boolean) => {
    pinned.current = next;
    setFollowing(next);
    if (next) setOffscreenNewCount(0);
  }, []);
  const pauseFollow = useCallback(() => follow(false), [follow]);

  // Smooth scrolling across unmeasured output would resolve row heights mid-flight.
  // Anchor to the header rather than the midpoint of a multi-screen tool response.
  function revealEvent(row: HTMLElement, expanded: boolean, immediate: boolean) {
    const target = expanded ? row.querySelector<HTMLElement>(":scope > .log-line") ?? row : row;
    jumpTarget.current = expanded ? target : null;
    target.scrollIntoView({ block: "center", behavior: immediate || expanded ? "auto" : "smooth" });
  }

  // Switching filters remounts the round disclosures. Keep the target anchored
  // through offscreen row measurement until the user takes over scrolling.
  const locateEvent = useCallback((row: HTMLElement, immediate: boolean) => {
    const target = row.querySelector<HTMLElement>(":scope > .log-line") ?? row;
    jumpTarget.current = target;
    follow(false);
    target.scrollIntoView?.({ block: "center", behavior: immediate ? "auto" : "smooth" });
  }, [follow]);

  // A short filtered list can clamp scrollTop before a scroll event arrives.
  // Save the unsearched view before React replaces the rows.
  const changing = useRef(false);
  const beforeFilter = useCallback(() => {
    const port = scrollport(controlsRef.current);
    const state = cache.read(viewKey);
    if (port && controlsRef.current && state && !query.trim()) {
      const saved = pinned.current && atEnd(port) ? "end" : capturePosition(port, controlsRef.current, listRef.current);
      cache.write(viewKey, { ...state, positions: { ...state.positions, [filter]: saved } });
    }
    changing.current = true;
    setOffscreenNewCount(0);
    pauseFollow();
  }, [cache, viewKey, filter, query, pauseFollow]);
  useLayoutEffect(() => {
    if (!changing.current) return;
    changing.current = false;
    const controls = controlsRef.current;
    const port = scrollport(controls);
    if (!port || !controls) return;
    const state = cache.read(viewKey);
    const position = query.trim() ? "top" : state?.positions?.[filter] ?? "top";
    follow(position === "end");
    restorePosition(port, controls, listRef.current, position);
    if (state) cache.write(viewKey, { ...state, position });
  }, [cache, viewKey, filter, query, follow]);

  // A page can land before the preceding scroll event is delivered. Pin in
  // the same commit so that event never sees a stale bottom offset.
  useLayoutEffect(() => {
    if (!pinned.current || !hasItems) return;
    const port = scrollport(controlsRef.current);
    if (port && !atEnd(port)) port.scrollTop = port.scrollHeight;
  }, [activity.items, activity.hasMore, hasItems]);

  // A sticky summary can be hundreds of rows away from its normal position.
  // Pin the visible timestamp while closing it, before the next paint.
  const toggleSection = useCallback((summary: HTMLElement, commit?: () => void) => {
    const section = summary.closest("details");
    if (!section) return;
    const port = scrollport(controlsRef.current);
    const top = summary.getBoundingClientRect().top;
    pauseFollow();
    if (commit) flushSync(commit);
    else section.open = !section.open;
    if (port) port.scrollTop += summary.getBoundingClientRect().top - top;
  }, [pauseFollow]);

  // Bulk disclosure can change thousands of rows above the viewport. Keep the
  // first visible event against the sticky controls unless following the tail.
  const anchor = useRef<{ row: Element; top: number } | { target: HTMLElement; end: boolean } | "end" | null>(null);
  const beforeRowToggle = useCallback((seq: number) => {
    const port = scrollport(controlsRef.current);
    const target = listRef.current?.querySelector<HTMLElement>(`[data-seq="${seq}"]`);
    if (port && target) anchor.current = { target, end: atEnd(port) };
    pauseFollow();
  }, [pauseFollow]);

  function beforeBulkToggle() {
    const controls = controlsRef.current;
    const port = scrollport(controls);
    if (!port || !controls || !listRef.current) return;
    if (atEnd(port)) {
      anchor.current = "end";
      follow(true);
      return;
    }
    const edge = activityEdge(port, controls);
    const row = boundaryRow(listRef.current.children, edge, true);
    if (row) anchor.current = { row, top: row.getBoundingClientRect().top };
  }
  useLayoutEffect(() => {
    const saved = anchor.current;
    if (!saved) return;
    anchor.current = null;
    const controls = controlsRef.current;
    const port = scrollport(controls);
    if (!port || !controls) return;
    if (saved === "end") {
      port.scrollTop = port.scrollHeight;
    } else if ("target" in saved) {
      // Reveal the newly opened body, but never scroll past its own header.
      const rect = saved.target.getBoundingClientRect();
      const edge = activityEdge(port, controls);
      const overflow = saved.end ? port.scrollHeight - port.clientHeight - port.scrollTop
        : rect.bottom - port.getBoundingClientRect().bottom;
      port.scrollTop += Math.max(0, Math.min(overflow, rect.top - edge));
      follow(atEnd(port));
    } else if (saved.row.isConnected) {
      const row = saved.row.closest(".activity-round:not([open])") ?? saved.row;
      const rect = row.getBoundingClientRect();
      const edge = activityEdge(port, controls);
      const top = saved.top + rect.height <= edge ? edge : saved.top;
      port.scrollTop += rect.top - top;
    }
  });

  useLayoutEffect(() => {
    const controls = controlsRef.current;
    if (!controls || (!hasItems && !embedded)) return;
    const reader = controls.closest<HTMLElement>(".detail-body");
    const split = controls.closest<HTMLElement>(".bench-split");
    const port = scrollport(controls);
    if (!port || !reader) return;
    const fitControls = (container: HTMLElement) => {
      // Don't pin the controls if they would cover the center of a jump target.
      controls.toggleAttribute("data-flow", container.clientHeight > 0 && controls.offsetHeight * 2 >= container.clientHeight);
    };
    fitControls(port);
    if (focusSeq === null && initialScroll.current != null) {
      restorePosition(port, controls, listRef.current, initialScroll.current);
      // Reveal the empty state and pagination even if the first page belongs
      // to earlier Rounds. A short placeholder can clamp the initial scroll.
      if (hasItems) initialScroll.current = undefined;
    }
    if (!hasItems) {
      // Ignore the scroll event from our own (possibly clamped) initial reveal.
      const initialTop = port.scrollTop;
      const onScroll = () => {
        if (port.scrollTop !== initialTop) initialScroll.current = undefined;
      };
      port.addEventListener("scroll", onScroll, { passive: true });
      return () => port.removeEventListener("scroll", onScroll);
    }
    // Crossing the single-column breakpoint swaps the scroll container. Browsers
    // can emit a scroll on the new container before the first resize callback.
    let current = port;
    // Short filters remove the scrollbar without changing the layout breakpoint.
    let width = reader.offsetWidth;
    const remember = (): ActivityPosition => pinned.current ? "end" : capturePosition(current, controls, listRef.current);
    let position = remember();
    const onScroll = (event: Event) => {
      const container = scrollport(controls);
      if (container !== current || container !== event.currentTarget || width !== reader.offsetWidth) return;
      // Shrinking to an empty search must not opt back into live following.
      const end = !!listRef.current && atEnd(container);
      follow(end && !jumpTarget.current);
      position = remember();
      const state = cache.read(viewKey);
      if (state) cache.write(viewKey, { ...state, position });
    };
    const resize = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(() => {
      const next = scrollport(controls);
      if (!next || !next.clientHeight) return;
      fitControls(next);
      const reflow = next !== current || width !== reader.offsetWidth;
      current = next;
      width = reader.offsetWidth;
      if (pinned.current) {
        if (!atEnd(current)) current.scrollTop = current.scrollHeight;
      } else if (jumpTarget.current?.isConnected) {
        // Offscreen rows can resolve over several layout passes. Only correct
        // the most recent jump, and relinquish it as soon as the user scrolls.
        const target = jumpTarget.current;
        const rect = target.getBoundingClientRect();
        if (rect.top < activityEdge(current, controls) || rect.bottom > current.getBoundingClientRect().bottom) {
          target.scrollIntoView({ block: "center", behavior: "auto" });
        }
      } else if (reflow && position !== "end") {
        restorePosition(current, controls, listRef.current, position);
      }
      position = remember();
    });
    const releaseJump = () => { jumpTarget.current = null; };
    const surface = split ?? reader;
    const actions = ["wheel", "touchstart", "pointerdown", "keydown"];
    for (const event of actions) surface.addEventListener(event, releaseJump, { capture: true, passive: true });
    resize?.observe(controls);
    if (controls.parentElement) resize?.observe(controls.parentElement);
    resize?.observe(reader);
    if (split) resize?.observe(split);
    reader?.addEventListener("scroll", onScroll, { passive: true });
    split?.addEventListener("scroll", onScroll, { passive: true });
    return () => {
      resize?.disconnect();
      for (const event of actions) surface.removeEventListener(event, releaseJump, true);
      reader?.removeEventListener("scroll", onScroll);
      split?.removeEventListener("scroll", onScroll);
    };
  }, [cache, embedded, focusSeq, follow, hasItems, viewKey]);

  useEffect(() => {
    if (lastSeq == null) return;
    const previous = seenMax.current;
    if (previous !== null && lastSeq <= previous) return;
    seenMax.current = lastSeq;
    if (previous === null || pinned.current) return;
    const incoming = activity.items.filter((item) =>
      item.seq > previous && matchesFilter(item, filter) && matchesSearch(item, query.trim()));
    setOffscreenNewCount((count) => count + incoming.length);
  }, [activity.items, filter, query, lastSeq]);

  const { hasMore, loading, loadingMore, awaitingFirstPage, error, loadMore } = activity;
  useEffect(() => {
    if (following && hasMore && hasItems && !loading && !loadingMore && !awaitingFirstPage && error === null) {
      void loadMore();
    }
  }, [following, hasItems, hasMore, loading, loadingMore, awaitingFirstPage, error, loadMore]);

  useEffect(() => {
    const sentinel = sentinelRef.current;
    if (!sentinel || following || !hasMore || loading || loadingMore || error !== null || typeof IntersectionObserver === "undefined") return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) void loadMore();
      },
      { rootMargin: "240px 0px" },
    );
    observer.observe(sentinel);
    return () => observer.disconnect();
  }, [following, hasMore, loading, loadingMore, error, loadMore]);

  function goToTop() {
    pauseFollow();
    const port = scrollport(controlsRef.current);
    if (!port) return;
    if (controlsRef.current) restorePosition(port, controlsRef.current, listRef.current, "top");
  }
  function goToBottom() {
    jumpTarget.current = null;
    follow(true);
    const port = scrollport(controlsRef.current);
    port?.scrollTo?.({ top: port.scrollHeight, behavior: "auto" });
  }
  return {
    listRef, controlsRef, sentinelRef, following, offscreenNewCount,
    goToTop, goToBottom, revealEvent, locateEvent, pauseFollow, toggleSection, beforeFilter, beforeBulkToggle, beforeRowToggle,
  };
}
