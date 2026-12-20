import { useEffect, useState } from "react";
import type { HubClient } from "../api/client";
import type { SpaceMessage } from "../api/types";
import type { useSpaceFeed } from "./useSpaceFeed";

export interface VisitInterval {
  readonly since: number;
  readonly until: number;
}

const AWAY_DIGEST_MS = 30 * 60 * 1000;

/** Visit timing is session memory only; it is never written to browser storage. */
export function useVisit(): VisitInterval | null {
  const [visit, setVisit] = useState<VisitInterval | null>(null);
  useEffect(() => {
    let lastActiveAt = Date.now();
    function visibility() {
      const now = Date.now();
      if (document.hidden) {
        lastActiveAt = now;
        return;
      }
      if (lastActiveAt > 0 && now - lastActiveAt > AWAY_DIGEST_MS) {
        setVisit({ since: lastActiveAt, until: now });
      }
      lastActiveAt = now;
    }
    document.addEventListener("visibilitychange", visibility);
    return () => document.removeEventListener("visibilitychange", visibility);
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
