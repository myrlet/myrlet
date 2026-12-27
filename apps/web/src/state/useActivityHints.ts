/**
 * Session-scoped Activity invalidation hints.
 *
 * A `task.activity` frame only names the Task; the open Activity tab decides
 * whether to re-read. Hints for the selected Task are retained; a reconnect
 * emits a Task-less hint so an open tab re-reads once.
 */

import { useCallback, useRef, useState } from "react";
import type { MutableRefObject, RefObject } from "react";

import type { HubEventEnvelope } from "../api/types";
import { activityTaskId } from "./activityEvents";
import type { ActivityHint } from "./useTaskActivity";

export function useActivityHints({
  selectedIdRef,
  unmountedRef,
}: {
  readonly selectedIdRef: RefObject<string | null>;
  readonly unmountedRef: MutableRefObject<boolean>;
}) {
  const [activityHint, setActivityHint] = useState<ActivityHint | null>(null);
  const activityRevisionRef = useRef(0);
  const pending = useRef<ActivityHint | null>(null);

  /**
   * Follow the selected task. Another Task's frame must not replace a pending
   * selected or reconnect hint in the same tick, or this Task's re-read is lost
   * until it is invalidated again.
   */
  const noteActivityHint = useCallback(
    (envelope: HubEventEnvelope) => {
      const taskId = activityTaskId(envelope);
      if (taskId === null || taskId !== selectedIdRef.current) {
        return;
      }
      activityRevisionRef.current += 1;
      pending.current = {
        taskId,
        revision: activityRevisionRef.current,
        createdAtMs: envelope.createdAtMs,
      };
    },
    [selectedIdRef],
  );

  // Publish once at the existing Snapshot debounce deadline, not once per SSE frame.
  const flushActivityHint = useCallback(() => {
    const hint = pending.current;
    pending.current = null;
    if (hint && hint.taskId === selectedIdRef.current) setActivityHint(hint);
  }, [selectedIdRef]);

  /**
   * A reconnect may have missed a `task.activity` frame. Ask the open Activity
   * tab to re-read its Task once the stream is back; it never polls.
   */
  const noteActivityReconnect = useCallback(() => {
    if (unmountedRef.current) {
      return;
    }
    activityRevisionRef.current += 1;
    pending.current = null;
    setActivityHint({ taskId: null, revision: activityRevisionRef.current });
  }, [unmountedRef]);

  const resetActivityHints = useCallback(() => {
    pending.current = null;
    activityRevisionRef.current = 0;
    setActivityHint(null);
  }, []);

  return {
    activityHint,
    noteActivityHint,
    flushActivityHint,
    noteActivityReconnect,
    resetActivityHints,
  };
}
