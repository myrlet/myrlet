/**
 * Recorded cancellation reasons for terminal Tasks whose one-line context is
 * otherwise ambiguous.
 *
 * The Snapshot carries `cancelState` but not the free-text reason, so the List
 * and Canvas ask for it lazily, only when a repeated title or a retry source
 * makes the reason part of disambiguating the row. The reader is deliberately
 * bounded and idempotent:
 *
 * - A Task is requested once; a concurrent read for the same Task is reused.
 * - At most `MAX_CONCURRENT` reads run at a time, with the rest queued.
 * - A selected Task's already-read detail supplies its reason without a read.
 * - A response for a replaced session (or after unmount) is discarded.
 * - A failed read stays unloaded, so the next invalidation retries it.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { RefObject } from "react";

import type { HubClient } from "../api/client";
import type { SnapshotTaskSummary, TaskRecord } from "../api/types";
import type { ConnectionStatus } from "./useHub";

/** Read cap: enough to fill a screen of ambiguous rows without a burst. */
const MAX_CONCURRENT = 6;

export function useCancelReasons(
  tasks: readonly SnapshotTaskSummary[],
  clientRef: RefObject<HubClient | null>,
  connection: ConnectionStatus,
  selectedTask: TaskRecord | null = null,
): ReadonlyMap<string, string> {
  const [reasons, setReasons] = useState<ReadonlyMap<string, string>>(() => new Map());
  const loadedRef = useRef(new Set<string>());
  const queuedRef = useRef(new Set<string>());
  const inFlightRef = useRef(new Set<string>());
  const queueRef = useRef<string[]>([]);
  const activeRef = useRef(0);
  const mountedRef = useRef(true);
  const pumpRef = useRef<() => void>(() => undefined);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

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

  /* Start queued reads up to the cap; each completion pumps the next. */
  const pump = useCallback(() => {
    const client = clientRef.current;
    if (!client) return;
    while (activeRef.current < MAX_CONCURRENT && queueRef.current.length > 0) {
      const taskId = queueRef.current.shift()!;
      queuedRef.current.delete(taskId);
      if (loadedRef.current.has(taskId) || inFlightRef.current.has(taskId)) {
        continue;
      }
      inFlightRef.current.add(taskId);
      activeRef.current += 1;
      void client
        .getTask(taskId)
        .then((response) => {
          if (!mountedRef.current || clientRef.current !== client) return;
          // A successful authoritative read is final for this Task, including
          // "no reason": negative results must not be re-fetched on every
          // Snapshot update.
          loadedRef.current.add(taskId);
          const reason = response.task?.cancelReason;
          if (reason == null || reason === "") return;
          setReasons((previous) => {
            if (previous.get(taskId) === reason) return previous;
            const next = new Map(previous);
            next.set(taskId, reason);
            return next;
          });
        })
        .catch(() => {
          // Left unloaded: the next Snapshot invalidation retries it.
        })
        .finally(() => {
          inFlightRef.current.delete(taskId);
          activeRef.current -= 1;
          if (mountedRef.current && clientRef.current === client) {
            pumpRef.current();
          }
        });
    }
  }, [clientRef]);

  useEffect(() => {
    pumpRef.current = pump;
  }, [pump]);

  /* Reuse the selected Task's authoritative detail when it already arrived.
     The read is final whether or not it carries a reason. */
  useEffect(() => {
    if (selectedTask === null) return;
    loadedRef.current.add(selectedTask.id);
    const reason = selectedTask.cancelReason;
    if (reason == null || reason === "") return;
    setReasons((previous) => {
      if (previous.get(selectedTask.id) === reason) return previous;
      const next = new Map(previous);
      next.set(selectedTask.id, reason);
      return next;
    });
  }, [selectedTask]);

  // Retried when the session reconnects (`connection` changes) so a read that
  // failed while the Hub was unreachable is not cached as permanently absent.
  useEffect(() => {
    if (clientRef.current === null) return;
    let added = false;
    for (const taskId of ambiguousIds) {
      if (
        loadedRef.current.has(taskId) ||
        queuedRef.current.has(taskId) ||
        inFlightRef.current.has(taskId)
      ) {
        continue;
      }
      queueRef.current.push(taskId);
      queuedRef.current.add(taskId);
      added = true;
    }
    if (added) {
      pumpRef.current();
    }
  }, [ambiguousIds, clientRef, connection]);

  return reasons;
}
