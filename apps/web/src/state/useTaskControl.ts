/**
 * Live Task control for one dispatched Task.
 *
 * Nothing about control is persisted or pushed by the Hub: there is no SSE
 * event, so the condition is read with `GET /v1/tasks/{id}/control` while the
 * Task detail is open (and immediately after each action), and only while the
 * Task is still `dispatched` and the page is visible.
 *
 * Every user action carries a fresh Client-chosen `requestId`. An `uncertain`
 * answer is never retried automatically: retrying re-sends the SAME request
 * (same ID, operation and message), which the Worker answers from its recorded
 * window instead of applying twice. An action reports `true` only for a
 * definitive answer, so a caller holding a draft keeps it on `uncertain`.
 */

import { useCallback, useEffect, useRef, useState } from "react";
import type { RefObject } from "react";

import type { HubClient } from "../api/client";
import { describeHubError } from "../api/errors";
import { HubApiError } from "../api/http";
import { isAbortError } from "../api/http";
import type {
  AppendDelivery,
  ExecutionControlState,
  TaskControlReply,
  TaskControlRequest,
} from "../api/types";

/** The status poll interval while the Task detail is open and visible. */
export const TASK_CONTROL_POLL_MS = 5_000;

export interface TaskControlAnswer {
  /** The exact request that produced this answer, so Retry can repeat it. */
  readonly request: TaskControlRequest;
  readonly reply: TaskControlReply;
}

export interface UseTaskControlOptions {
  /** The Task whose detail is open; `null` disables every read. */
  readonly taskId: string | null;
  /** Whether live control applies (dispatched interactive Task) and is visible. */
  readonly active: boolean;
  readonly clientRef: RefObject<HubClient | null>;
}

export interface TaskControlState {
  /** Latest successful status read (any outcome, including `unavailable`). */
  readonly status: TaskControlReply | null;
  /**
   * Latest action answer, kept until the next answer replaces it or the Task
   * changes, so a failed retry still offers the same uncertain request.
   */
  readonly answer: TaskControlAnswer | null;
  /**
   * The freshest live state observed, from either a status read or an action
   * answer. Whichever committed last wins, so an answer's immediate state is
   * replaced by the status read that follows it.
   */
  readonly state: ExecutionControlState | null;
  /** An action or status read is in flight; actions are disabled meanwhile. */
  readonly busy: boolean;
  /** Why the last action could not be sent (HTTP/network), not a control answer. */
  readonly error: string | null;
  /** The status read failed (HTTP/network), as opposed to answering `unavailable`. */
  readonly statusError: string | null;
  /** `true` when the last answer was `uncertain`; Retry repeats the same request. */
  readonly retryable: boolean;
  /**
   * Each action resolves to `true` only when the request reached the Hub and its
   * answer is definitive (`accepted`, `rejected`, `unsupported`, `unavailable`).
   * An `uncertain` answer — whether the Hub reported it or a transport failure
   * was ambiguous (status 0 or 5xx) — resolves `false` and keeps the exact
   * request for an explicit same-ID retry.
   */
  readonly pause: () => Promise<boolean>;
  readonly resume: (message?: string) => Promise<boolean>;
  readonly append: (message: string, delivery: AppendDelivery) => Promise<boolean>;
  /** Re-send the exact uncertain request; never called automatically. */
  readonly retryUncertain: () => Promise<void>;
  /** Read the live condition now (also used by the UI's status Retry). */
  readonly refresh: () => Promise<void>;
}

const REQUEST_ID_PATTERN = /[^A-Za-z0-9_-]/g;

/** Fresh `[A-Za-z0-9_-]` request ID, at most 64 characters. */
export function createControlRequestId(): string {
  const source =
    typeof crypto !== "undefined" && typeof crypto.randomUUID === "function"
      ? crypto.randomUUID()
      : `${Date.now().toString(36)}_${Math.random().toString(36).slice(2)}`;
  const safe = source.replace(REQUEST_ID_PATTERN, "").slice(0, 64);
  return safe === "" ? `req_${Date.now().toString(36)}` : safe;
}

export function useTaskControl({
  taskId,
  active,
  clientRef,
}: UseTaskControlOptions): TaskControlState {
  const [status, setStatus] = useState<TaskControlReply | null>(null);
  const [answer, setAnswer] = useState<TaskControlAnswer | null>(null);
  const [liveState, setLiveState] = useState<ExecutionControlState | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [statusError, setStatusError] = useState<string | null>(null);

  const mountedRef = useRef(true);
  const busyRef = useRef(false);
  const statusInFlightRef = useRef(false);
  /** A status read was requested while one was in flight; run it afterwards. */
  const pendingReadRef = useRef(false);
  /** Latest `readStatus`, so a trailing read can call the current closure. */
  const readStatusRef = useRef<() => Promise<void>>(async () => undefined);
  /** Fences status reads against a newer Task, action, or unmount. */
  const statusTokenRef = useRef(0);
  /** Fences action answers against a newer action or Task selection. */
  const actionTokenRef = useRef(0);
  const taskIdRef = useRef(taskId);
  taskIdRef.current = taskId;
  const activeRef = useRef(active);
  activeRef.current = active;

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      statusTokenRef.current += 1;
      actionTokenRef.current += 1;
    };
  }, []);

  /* A different Task starts from nothing: the previous live condition and the
     previous answer describe another execution. */
  useEffect(() => {
    setStatus(null);
    setAnswer(null);
    setLiveState(null);
    setError(null);
    setStatusError(null);
    setBusy(false);
    busyRef.current = false;
    statusInFlightRef.current = false;
    pendingReadRef.current = false;
    statusTokenRef.current += 1;
    actionTokenRef.current += 1;
  }, [taskId]);

  const readStatus = useCallback(async (): Promise<void> => {
    if (!active) return;
    const client = clientRef.current;
    const requestTaskId = taskIdRef.current;
    if (client === null || requestTaskId === null) return;
    if (statusInFlightRef.current) {
      /* A status read already in flight may have started before the action;
         schedule one more so the freshest state is always observed. */
      pendingReadRef.current = true;
      return;
    }

    statusInFlightRef.current = true;
    const token = ++statusTokenRef.current;
    const isCurrent = () =>
      mountedRef.current &&
      token === statusTokenRef.current &&
      taskIdRef.current === requestTaskId &&
      clientRef.current === client;

    try {
      const reply = await client.getTaskControl(requestTaskId);
      if (!isCurrent()) return;
      setStatus(reply);
      setStatusError(null);
      /* An unavailable read carries no state; keeping the previous condition
         would claim a live execution that is gone. */
      setLiveState(reply.state ?? null);
    } catch (readError) {
      if (isAbortError(readError) || !isCurrent()) return;
      setStatusError(describeHubError(readError, "The live condition could not be read."));
    } finally {
      statusInFlightRef.current = false;
      if (pendingReadRef.current) {
        pendingReadRef.current = false;
        void readStatusRef.current();
      }
    }
  }, [active, clientRef]);
  readStatusRef.current = readStatus;

  /* Poll while the detail is open, skipping a hidden page; becoming visible
     reads at once rather than waiting for the next tick. */
  useEffect(() => {
    if (!active) return;
    let cancelled = false;
    const tick = () => {
      if (cancelled) return;
      if (typeof document !== "undefined" && document.visibilityState === "hidden") {
        return;
      }
      void readStatus();
    };
    tick();
    const interval = window.setInterval(tick, TASK_CONTROL_POLL_MS);
    const onVisibility = () => {
      if (document.visibilityState !== "hidden") tick();
    };
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      cancelled = true;
      window.clearInterval(interval);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [active, readStatus, taskId]);

  const send = useCallback(
    async (request: TaskControlRequest): Promise<boolean> => {
      const client = clientRef.current;
      const requestTaskId = taskIdRef.current;
      if (!activeRef.current || client === null || requestTaskId === null || busyRef.current) {
        return false;
      }

      busyRef.current = true;
      setBusy(true);
      setError(null);
      /* The previous answer stays visible until this one replaces it: after a
         failed retry, an `uncertain` answer must still offer the same request
         again, because only that repeated ID is safe. */
      const token = ++actionTokenRef.current;
      try {
        const reply = await client.sendTaskControl(requestTaskId, request);
        if (
          !mountedRef.current ||
          token !== actionTokenRef.current ||
          taskIdRef.current !== requestTaskId ||
          clientRef.current !== client
        ) {
          return false;
        }
        setAnswer({ request, reply });
        if (reply.state !== undefined) {
          setLiveState(reply.state);
        }
        /* The answer's own state can be stale by the next tick; read again now
           (the contract asks for an immediate status read after each action). */
        void readStatus();
        /* Only a definitive answer may release a caller's draft; an `uncertain`
           one is retried with the same request ID. */
        return reply.outcome !== "uncertain";
      } catch (sendError) {
        if (isAbortError(sendError) || token !== actionTokenRef.current) return false;
        /* A network failure (status 0) or a 5xx may arrive after the Hub or the
           Worker already applied the request. Keeping the exact request is the
           only safe retry: repeating a new ID could apply it twice. */
        const ambiguous =
          sendError instanceof HubApiError &&
          (sendError.status === 0 || sendError.status >= 500);
        if (ambiguous) {
          setAnswer({
            request,
            reply: {
              taskId: requestTaskId,
              requestId: request.requestId,
              operation: request.operation,
              outcome: "uncertain",
            },
          });
          return false;
        }
        setError(
          describeHubError(sendError, "The live control request could not be sent."),
        );
        return false;
      } finally {
        busyRef.current = false;
        if (mountedRef.current) setBusy(false);
      }
    },
    [clientRef, readStatus],
  );

  const pause = useCallback(
    () => send({ requestId: createControlRequestId(), operation: "pause" }),
    [send],
  );

  const resume = useCallback(
    (message?: string): Promise<boolean> => {
      const trimmed = message?.trim() ?? "";
      return send({
        requestId: createControlRequestId(),
        operation: "resume",
        ...(trimmed === "" ? {} : { message: trimmed }),
      });
    },
    [send],
  );

  const append = useCallback(
    (message: string, delivery: AppendDelivery): Promise<boolean> =>
      send({
        requestId: createControlRequestId(),
        operation: "append",
        message: message.trim(),
        delivery,
      }),
    [send],
  );

  const retryUncertain = useCallback(async () => {
    if (answer === null || answer.reply.outcome !== "uncertain") return;
    await send(answer.request);
  }, [answer, send]);

  const refresh = useCallback(() => readStatus(), [readStatus]);

  return {
    status,
    answer,
    state: liveState,
    busy,
    error,
    statusError,
    retryable: answer?.reply.outcome === "uncertain",
    pause,
    resume,
    append,
    retryUncertain,
    refresh,
  };
}
