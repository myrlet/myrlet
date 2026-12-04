import { useEffect, useRef, useState } from "react";
import type { HubClient } from "../api/client";
import type { ActivityItem } from "../api/types";

export function useLatestActivity(
  client: HubClient | null, taskId: string, count: number, revision?: number,
): ActivityItem | null {
  const [last, setLast] = useState<{ client: HubClient; taskId: string; item: ActivityItem | null } | null>(null);
  const tail = useRef<{ client: HubClient; taskId: string; seq: number } | null>(null);

  useEffect(() => {
    if (!client) return;
    let cancelled = false;
    const known = tail.current;
    const knownSeq = known?.client === client && known.taskId === taskId ? known.seq : 0;
    // With N distinct nonnegative sequences the last is at least N-1. Include
    // the last observed item as well, since its status or text can be revised.
    const lowerBound = Math.max(count - 1, knownSeq);
    async function read(source: HubClient) {
      let cursor = lowerBound > 0 ? lowerBound - 1 : null;
      let scannedFromStart = cursor === null;
      let latest: ActivityItem | null = null;
      let seq = 0;
      while (!cancelled) {
        const page = await source.getTaskActivity(taskId, cursor, 100);
        if (cancelled) return;
        for (const item of page.items) {
          seq = item.seq;
          if (item.kind === "toolCall" || (item.kind === "message" && item.text?.trim())) latest = item;
        }
        if (page.truncated) {
          if (page.nextSeq == null || page.nextSeq <= (cursor ?? -1)) return;
          cursor = page.nextSeq;
        } else if (!latest && !scannedFromStart) {
          // Only prompts or blank messages in the tail: find the last usable row.
          cursor = null;
          scannedFromStart = true;
        } else {
          tail.current = { client: source, taskId, seq };
          setLast({ client: source, taskId, item: latest });
          return;
        }
      }
    }
    // Keep the last observation on a read error. The next Hub hint retries.
    void read(client).catch(() => {});
    return () => { cancelled = true; };
  }, [client, taskId, count, revision]);

  return last && last.client === client && last.taskId === taskId ? last.item : null;
}
