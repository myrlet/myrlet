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
import type { CancelState, SnapshotTaskSummary, TaskRecord } from "../api/types";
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
  /** Last cancellation answer the Snapshot reported for each ambiguous Task. */
  const cancelStatesRef = useRef(new Map<string, CancelState | null>());
  /** Tasks whose cached reason is non-empty; a positive result is never re-read. */
  const hasReasonRef = useRef(new Set<string>());

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const ambiguousTasks = useMemo(() => {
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
      .map((task) => ({ id: task.id, cancelState: task.cancelState }));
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
      const cancelStateAtStart = cancelStatesRef.current.get(taskId) ?? null;
      void client
        .getTask(taskId)
        .then((response) => {
          if (!mountedRef.current || clientRef.current !== client) return;
          // A related-summary response carries no cancellation reason.
          const reason = "task" in response ? response.task.cancelReason : null;
          if (reason == null || reason === "") {
            // A successful authoritative read is final for this Task, including
            // "no reason": negative results must not be re-fetched on every
            // Snapshot update. If the Worker reported a cancellation answer while
            // the read was in flight, this empty answer is already stale, so the
            // Task stays unloaded and is read again for the new answer.
            if (cancelStatesRef.current.get(taskId) === cancelStateAtStart) {
              loadedRef.current.add(taskId);
            } else {
              queueRef.current.push(taskId);
              queuedRef.current.add(taskId);
            }
            return;
          }
          loadedRef.current.add(taskId);
          hasReasonRef.current.add(taskId);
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
    hasReasonRef.current.add(selectedTask.id);
    setReasons((previous) => {
      if (previous.get(selectedTask.id) === reason) return previous;
      const next = new Map(previous);
      next.set(selectedTask.id, reason);
      return next;
    });
  }, [selectedTask]);

  // Retried when the session reconnects (`connection` changes) so a read that
  // failed while the Hub was unreachable is not cached as permanently absent.
  // A changed cancellation answer invalidates only a negative cache entry: the
  // Worker's report arrives through the same Snapshot refresh, so the Task is
  // queued again and the UI receives the new reason.
  useEffect(() => {
    if (clientRef.current === null) return;
    let added = false;
    for (const task of ambiguousTasks) {
      const known = cancelStatesRef.current.has(task.id);
      const stateChanged = known && cancelStatesRef.current.get(task.id) !== task.cancelState;
      cancelStatesRef.current.set(task.id, task.cancelState);
      if (stateChanged && !hasReasonRef.current.has(task.id)) {
        loadedRef.current.delete(task.id);
      }
      if (
        loadedRef.current.has(task.id) ||
        queuedRef.current.has(task.id) ||
        inFlightRef.current.has(task.id)
      ) {
        continue;
      }
      queueRef.current.push(task.id);
      queuedRef.current.add(task.id);
      added = true;
    }
    if (added) {
      pumpRef.current();
    }
  }, [ambiguousTasks, clientRef, connection]);

  return reasons;
}
