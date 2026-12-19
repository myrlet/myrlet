import { useEffect, useState } from "react";
import type { HubClient } from "../api/client";
import type { SpaceMessage } from "../api/types";
import type { useSpaceFeed } from "./useSpaceFeed";

const visitKey = "myrlet.lastVisitedAt";
function lastVisit() {
  try { return Number(localStorage.getItem(visitKey)); } catch { return 0; }
}
function recordVisit() {
  try { localStorage.setItem(visitKey, String(Date.now())); } catch { /* Private browsing. */ }
}
function readInterval() {
  const since = lastVisit();
  const until = Date.now();
  return since > 0 && until - since > 1800000 ? { since, until } : null;
}
export function useVisit() {
  const [visit, setVisit] = useState(readInterval);
  useEffect(() => {
    function visibility() {
      if (!document.hidden) {
        const interval = readInterval();
        if (interval) setVisit(interval);
      }
      recordVisit();
    }
    recordVisit();
    document.addEventListener("visibilitychange", visibility);
    window.addEventListener("pagehide", recordVisit);
    const timer = window.setInterval(() => { if (!document.hidden) recordVisit(); }, 60000);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", visibility);
      window.removeEventListener("pagehide", recordVisit);
    };
  }, []);
  return visit;
}

/** Keep recent PR state consistent across refreshes. Only the digest needs older coverage.
 * The live Chat reader retains its own cursor and scroll position. */
export function useReviewHistory(client: HubClient | null, feed: ReturnType<typeof useSpaceFeed>, visitStart?: number) {
  const [dayStart] = useState(() => Date.now() - 24 * 60 * 60 * 1000);
  const since = Math.min(visitStart ?? dayStart, dayStart);
  const { cursor, messages } = feed;
  const oldest = messages[0];
  const space = oldest?.spaceId;
  const needed = !!(oldest && oldest.createdAtMs > since && cursor);
  const [history, setHistory] = useState<{
    client: HubClient; space: string; since: number; cursor: string; rows: SpaceMessage[]; partial: boolean;
  }>();
  useEffect(() => {
    if (!client || !space || !cursor || !needed) {
      setHistory(undefined);
      return;
    }
    const controller = new AbortController();
    const { signal } = controller;
    void (async () => {
      const rows: SpaceMessage[] = [];
      const seen = new Set<string>();
      let before: string | null = cursor;
      try {
        while (before && !seen.has(before) && seen.size < 10) {
          seen.add(before);
          const page = await client.listSpaceMessages(space, before, signal, 50);
          if (signal.aborted) return;
          const visible = page.messages.filter(m => m.spaceId === space && m.visibility === "space");
          rows.push(...visible.filter(m => m.createdAtMs > since && /\[(review-requested|changes-requested|approved|merged)\]/i.test(m.markdown)));
          before = visible.some(m => m.createdAtMs <= since) ? null : page.nextCursor;
        }
      } catch { /* A missing page leaves the digest explicitly partial. */ }
      if (!signal.aborted) setHistory({ client, space, since, cursor, rows: rows.reverse(), partial: !!before });
    })();
    return () => controller.abort();
  }, [client, space, since, cursor, needed]);
  if (!needed) return { rows: undefined, partial: false };
  return history && history.client === client && history.space === space && history.since === since && history.cursor === cursor
    ? history : { rows: undefined, partial: true };
}
