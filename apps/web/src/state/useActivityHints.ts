/**
 * Session-scoped Activity invalidation hints.
 *
 * A `task.activity` frame only names the Task; the open Activity tab decides
 * whether to re-read. Hints for the preview target or the selected Task are
 * retained; a reconnect emits a Task-less hint so an open tab re-reads once.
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
  const previewActivityId = useRef<string | null>(null);
  const activityRevisionRef = useRef(0);

  const watchPreviewActivity = useCallback((taskId: string | null) => {
    previewActivityId.current = taskId;
  }, []);

  /**
   * Follow the open preview/log target or, by default, the selected task. Another
   * Task's frame must not replace a pending selected or reconnect hint in the
   * same tick, or this Task's re-read is lost until it is invalidated again.
   */
  const noteActivityHint = useCallback(
    (envelope: HubEventEnvelope) => {
      const taskId = activityTaskId(envelope);
      if (taskId === null || taskId !== (previewActivityId.current ?? selectedIdRef.current)) {
        return;
      }
      activityRevisionRef.current += 1;
      setActivityHint({
        taskId,
        revision: activityRevisionRef.current,
        createdAtMs: envelope.createdAtMs,
      });
    },
    [selectedIdRef],
  );

  /**
   * A reconnect may have missed a `task.activity` frame. Ask the open Activity
   * tab to re-read its Task once the stream is back; it never polls.
   */
  const noteActivityReconnect = useCallback(() => {
    if (unmountedRef.current) {
      return;
    }
    activityRevisionRef.current += 1;
    setActivityHint({ taskId: null, revision: activityRevisionRef.current });
  }, [unmountedRef]);

  const resetActivityHints = useCallback(() => {
    previewActivityId.current = null;
    activityRevisionRef.current = 0;
    setActivityHint(null);
  }, []);

  return {
    activityHint,
    watchPreviewActivity,
    noteActivityHint,
    noteActivityReconnect,
    resetActivityHints,
  };
}
