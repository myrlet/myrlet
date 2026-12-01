/**
 * Recorded cancellation reasons for terminal Tasks whose one-line context is
 * otherwise ambiguous.
 *
 * The Snapshot carries `cancelState` but not the free-text reason, so the List
 * and Canvas ask for it lazily, once per Task, and only when a repeated title or
 * a retry source makes the reason part of disambiguating the row. A Session
 * change starts with an empty map; a transient read failure is retried on the
 * next invalidation rather than shown as missing.
 */

import { useEffect, useMemo, useRef, useState } from "react";
import type { RefObject } from "react";

import type { HubClient } from "../api/client";
import type { SnapshotTaskSummary } from "../api/types";
import type { ConnectionStatus } from "./useHub";

export function useCancelReasons(
  tasks: readonly SnapshotTaskSummary[],
  clientRef: RefObject<HubClient | null>,
  connection: ConnectionStatus,
): ReadonlyMap<string, string> {
  const [reasons, setReasons] = useState<ReadonlyMap<string, string>>(() => new Map());
  const loadedRef = useRef(new Set<string>());

  const ambiguousIds = useMemo(() => {
    const titleCounts = new Map<string, number>();
    for (const task of tasks) {
      titleCounts.set(task.title, (titleCounts.get(task.title) ?? 0) + 1);
    }
    return tasks
      .filter(
        (task) =>
          task.status === "cancelled" &&
          ((titleCounts.get(task.title) ?? 0) > 1 || task.sourceTaskId !== null),
      )
      .map((task) => task.id);
  }, [tasks]);

  // Retried when the session reconnects (`connection` changes) so a read that
  // failed while the Hub was unreachable is not cached as permanently absent.
  useEffect(() => {
    const client = clientRef.current;
    if (client === null) return;
    const ids = ambiguousIds.filter((taskId) => !loadedRef.current.has(taskId));
    if (ids.length === 0) return;
    let current = true;
    for (const taskId of ids) {
      void client
        .getTask(taskId)
        .then((response) => {
          loadedRef.current.add(taskId);
          const reason = response.task?.cancelReason;
          if (!current || reason == null || reason === "") return;
          setReasons((previous) => {
            const next = new Map(previous);
            next.set(taskId, reason);
            return next;
          });
        })
        .catch(() => undefined);
    }
    return () => {
      current = false;
    };
  }, [ambiguousIds, clientRef, connection]);

  return reasons;
}
