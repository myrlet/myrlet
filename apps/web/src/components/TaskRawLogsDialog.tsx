/**
 * Reusable Raw Logs reader.
 *
 * The Task detail panel and the workspace hover card both open this native
 * modal, so it never changes the current selection and the surface underneath
 * stays mounted. When the caller already holds the full Task record it is used
 * as-is; otherwise the record is read from the Hub here, fenced to the Task id
 * and the live session so a late response for an abandoned read never commits.
 *
 * The Activity timeline itself is `ActivityTabView`: pagination, search,
 * filters, per-item context, copy actions, and complete tool input/output all
 * stay in that view. `activityCount` and the live `task.activity` hint only
 * tell it when the captured timeline grew.
 */

import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { RefObject } from "react";
import { X } from "lucide-react";

import type { HubClient } from "../api/client";
import type { TaskRecord } from "../api/types";
import type { ActivityHint } from "../state/useTaskActivity";
import { useActivityAutoRead, useTaskActivity } from "../state/useTaskActivity";
import { ActivityTabView } from "./taskDetail/ActivityTabView";
import { DetailErrorNotice } from "./taskDetail/DetailErrorNotice";
import "./task-raw-logs-dialog.css";

export interface TaskRawLogsDialogProps {
  readonly taskId: string;
  /** The full Task record when the opener already has it; read from the Hub otherwise. */
  readonly task?: TaskRecord | null;
  /** Captured Activity count when only a summary is available. */
  readonly activityCount?: number;
  readonly clientRef: RefObject<HubClient | null>;
  readonly activityHint?: ActivityHint | null;
  readonly onCopyText: (label: string, text: string) => void;
  readonly onClose: () => void;
}

export function TaskRawLogsDialog({
  taskId,
  task = null,
  activityCount,
  clientRef,
  activityHint = null,
  onCopyText,
  onClose,
}: TaskRawLogsDialogProps) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const closeRef = useRef<HTMLButtonElement>(null);
  const restoreFocusRef = useRef<HTMLElement | null>(null);
  const requestRef = useRef(0);
  const closedRef = useRef(false);

  const [resolved, setResolved] = useState<TaskRecord | null>(task);
  const [fetching, setFetching] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [retryNonce, setRetryNonce] = useState(0);

  // Every close path (Escape, backdrop, X, back) reports exactly once so the
  // opener's state mirrors the actual dialog state.
  const close = useCallback(() => {
    if (closedRef.current) return;
    closedRef.current = true;
    const dialog = dialogRef.current;
    if (dialog?.open) dialog.open = false;
    onClose();
  }, [onClose]);

  // A dialog owns the top layer until it is removed; open it once on mount.
  useLayoutEffect(() => {
    const dialog = dialogRef.current;
    if (dialog === null) return;
    restoreFocusRef.current =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    if (!dialog.open) dialog.showModal();
    const frame = window.requestAnimationFrame(() => closeRef.current?.focus());
    return () => {
      window.cancelAnimationFrame(frame);
      if (dialog.open) dialog.close();
      const target = restoreFocusRef.current;
      if (target !== null && target !== document.body && target.isConnected) {
        window.requestAnimationFrame(() => target.focus({ preventScroll: true }));
      }
    };
  }, []);

  // A caller that supplies the full record needs no read. Otherwise fetch it,
  // fenced to this Task and this attempt; the previous read is abandoned when
  // the Task changes, the record arrives from the caller, or Retry starts.
  useEffect(() => {
    const supplied = task !== null && task.id === taskId ? task : null;
    setResolved(supplied);
    setLoadError(null);
    setFetching(false);
    if (supplied !== null) return;

    const client = clientRef.current;
    if (client === null) return;
    const token = ++requestRef.current;
    let cancelled = false;
    setFetching(true);
    void client.getTask(taskId).then(
      (response) => {
        if (cancelled || token !== requestRef.current) return;
        if (response.task === null) {
          setLoadError("This Task could not be found on the Hub.");
        } else {
          setResolved(response.task);
        }
        setFetching(false);
      },
      (error: unknown) => {
        if (cancelled || token !== requestRef.current) return;
        setLoadError(
          error instanceof Error ? error.message : "Raw Logs could not be loaded.",
        );
        setFetching(false);
      },
    );
    return () => {
      cancelled = true;
    };
  }, [clientRef, retryNonce, task, taskId]);

  const activeTask = task !== null && task.id === taskId ? task : resolved;
  const currentActivityCount = activityCount ?? activeTask?.activityCount ?? 0;
  const activity = useTaskActivity({ taskId, clientRef });
  useActivityAutoRead(activity, {
    taskId,
    activityCount: currentActivityCount,
    active: activeTask !== null,
    hint: activityHint,
  });

  const retryTask = useCallback(() => setRetryNonce((value) => value + 1), []);

  return (
    <dialog
      ref={dialogRef}
      className="task-raw-logs-dialog"
      aria-label="Task execution details"
      onCancel={(event) => {
        event.preventDefault();
        close();
      }}
      onClick={(event) => {
        if (event.target === event.currentTarget) close();
      }}
    >
      <header className="raw-logs-dialog-head">
        <div className="raw-logs-dialog-heading">
          <h2 className="raw-logs-dialog-title">Raw Logs</h2>
          <span className="raw-logs-dialog-subject" title={activeTask?.task.title ?? taskId}>
            {activeTask?.task.title ?? taskId}
          </span>
        </div>
        <button ref={closeRef}
          type="button"
          className="icon-button"
          aria-label="关闭"
          title="关闭"
          onClick={close}
        >
          <X size={15} aria-hidden="true" />
        </button>
      </header>

      <div className="raw-logs-dialog-body raw-logs">
        {activeTask === null ? (
          loadError !== null ? (
            <DetailErrorNotice
              message={loadError}
              busy={fetching}
              onRetry={retryTask}
              onDismiss={close}
            />
          ) : (
            <p className="detail-empty raw-logs-dialog-loading" role="status">
              {fetching || clientRef.current !== null
                ? "Loading Raw Logs…"
                : "Connect to the Hub to read Raw Logs."}
            </p>
          )
        ) : (
          <>
            {activeTask.harnessSummary?.trim() ? (
              <details className="raw-logs-dialog-summary">
                <summary>Harness 最后消息</summary>
                <p>{activeTask.harnessSummary}</p>
              </details>
            ) : null}
            <ActivityTabView
              task={activeTask}
              activity={activity}
              onCopyText={onCopyText}
            />
          </>
        )}
      </div>
    </dialog>
  );
}
