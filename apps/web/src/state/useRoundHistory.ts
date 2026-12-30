/**
 * Bounded, paginated Round history for one Task, plus one Round's detail.
 *
 * Reads are fenced to the selected Task and the live Hub session, so a late page
 * for an abandoned selection or a replaced session never commits. Rounds are
 * ascending by `number`; `nextAfter` is the Hub cursor. Nothing polls: the
 * workbench re-reads when the Task's derived Round statistics change, and the
 * user opens a Round explicitly to read its detail.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { RefObject } from "react";

import type { HubClient } from "../api/client";
import { tokenCount } from "../model/triage";
import { isAbortError } from "../api/http";
import { readCachedTaskRound, roundGeneration } from "./taskEntityCache";
import type { RoundDetail, RoundPage, RoundSummary, TaskRecord } from "../api/types";

const NO_ROUNDS: readonly RoundSummary[] = [];

/** One page of Round history as the Hub returned it, tagged with its session. */
interface RoundHistory {
  readonly taskId: string;
  readonly client: HubClient;
  readonly rounds: readonly RoundSummary[];
  readonly nextAfter: number | null;
  readonly hasMore: boolean;
}

export interface RoundHistoryState {
  readonly rounds: readonly RoundSummary[];
  readonly loading: boolean;
  readonly loadingMore: boolean;
  readonly error: string | null;
  readonly hasMore: boolean;
  readonly loadMore: () => Promise<void>;
  readonly retry: () => Promise<void>;
  /**
   * The first read is expected to start now: derived from current state so the
   * panel is honest on the first paint, and false when no read can start.
   */
  readonly awaitingFirstPage: boolean;
}

const PAGE_SIZE = 20;

/** Merge ascending pages, keeping one summary per Round number. */
export function mergeRoundPages(
  current: readonly RoundSummary[],
  incoming: readonly RoundSummary[],
): RoundSummary[] {
  const byNumber = new Map<number, RoundSummary>();
  for (const round of current) byNumber.set(round.number, round);
  for (const round of incoming) byNumber.set(round.number, round);
  return [...byNumber.values()].sort((a, b) => a.number - b.number);
}

/** The rail and Activity share one paged read, including any continuation. */
export function useTaskRoundHistory(task: TaskRecord | null | undefined, clientRef: RefObject<HubClient | null>) {
  const stats = task?.rounds;
  const generation = roundGeneration(clientRef.current, task?.id ?? null);
  return useRoundHistory({
    taskId: task && task.rounds.observed > 0 ? task.id : null,
    clientRef,
    revision: stats ? [generation, stats.observed, stats.settled, stats.knownSteps, stats.completedSteps, tokenCount(stats.usage)].join(":") : 0,
  });
}

export function useRoundHistory({
  taskId,
  clientRef,
  revision,
}: {
  readonly taskId: string | null;
  readonly clientRef: RefObject<HubClient | null>;
  /** Changes when the Task's derived Round stats change; triggers a fresh read. */
  readonly revision: string | number;
}): RoundHistoryState {
  const [history, setHistory] = useState<RoundHistory | null>(null);
  const [loading, setLoading] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const tokenRef = useRef(0);
  const abortRef = useRef<AbortController | null>(null);
  const mountedRef = useRef(true);
  const currentTaskRef = useRef<string | null>(taskId);
  currentTaskRef.current = taskId;
  const historyRef = useRef<RoundHistory | null>(history);
  useEffect(() => {
    historyRef.current = history;
  }, [history]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      abortRef.current?.abort();
      abortRef.current = null;
    };
  }, []);

  const load = useCallback(
    async (mode: "first" | "more"): Promise<void> => {
      const client = clientRef.current;
      const requestTaskId = taskId;
      if (client === null || requestTaskId === null) return;
      const previous = historyRef.current;
      const usable = previous !== null && previous.client === client && previous.taskId === requestTaskId ? previous : null;
      // Only the tail can contain the open Round. Refresh it when a fully
      // loaded history spans more than one page, leaving room for new Rounds.
      const tail = usable && !usable.hasMore && usable.rounds.length >= PAGE_SIZE
        ? usable.rounds.at(-2)?.number ?? null
        : null;
      const after = mode === "more" ? usable?.nextAfter ?? null : tail;
      if (mode === "more" && (usable === null || usable.nextAfter === null)) return;

      const token = ++tokenRef.current;
      abortRef.current?.abort();
      const controller = new AbortController();
      abortRef.current = controller;
      const isCurrent = () =>
        mountedRef.current &&
        tokenRef.current === token &&
        clientRef.current === client &&
        currentTaskRef.current === requestTaskId;

      if (mode === "more") setLoadingMore(true);
      else setLoading(true);
      setError(null);
      try {
        const page: RoundPage = await client.getTaskRounds(requestTaskId, after, PAGE_SIZE, controller.signal);
        if (!isCurrent()) return;
        // Do not rewind an outstanding continuation when refreshing the head.
        const nextAfter =
          mode === "more" ? page.nextAfter : usable?.nextAfter ?? page.nextAfter;
        const next: RoundHistory = {
          taskId: requestTaskId,
          client,
          rounds: mergeRoundPages(usable?.rounds ?? [], page.rounds),
          nextAfter,
          // The Hub returns an explicit cursor; a null cursor is the last page.
          hasMore: nextAfter !== null,
        };
        historyRef.current = next;
        setHistory(next);
      } catch (loadError) {
        if (isAbortError(loadError) || !isCurrent()) return;
        setError(loadError instanceof Error ? loadError.message : "The Round history could not be loaded.");
      } finally {
        if (isCurrent()) {
          setLoading(false);
          setLoadingMore(false);
        }
      }
    },
    [clientRef, taskId],
  );

  // A reconnected session may replace one non-null client with another.
  const session = clientRef.current;
  const refreshed = useRef(revision);
  useEffect(() => {
    abortRef.current?.abort();
    tokenRef.current += 1;
    refreshed.current = revision;
    setHistory((current) => current?.taskId === taskId && current.client === session ? current : null);
    setError(null);
    if (taskId !== null && session !== null) void load("first");
  }, [session, load, taskId]);

  // A stats refresh must not cancel the operator's continuation. Coalesce
  // revisions during paging, then refresh against the newly merged history.
  useEffect(() => {
    if (loadingMore || refreshed.current === revision) return;
    refreshed.current = revision;
    void load("first");
  }, [revision, loadingMore, load]);

  const loadMore = useCallback(() => load("more"), [load]);
  const retry = useCallback(() => load("first"), [load]);

  const current =
    history !== null && history.taskId === taskId && history.client === clientRef.current ? history : null;
  const client = clientRef.current;

  return useMemo(() => ({
    rounds: current?.rounds ?? NO_ROUNDS,
    loading,
    loadingMore,
    error,
    hasMore: current?.hasMore ?? false,
    loadMore,
    retry,
    awaitingFirstPage:
      current === null &&
      taskId !== null &&
      client !== null &&
      !loading &&
      error === null,
  }), [current, loading, loadingMore, error, loadMore, retry, taskId, client]);
}

/** One Round's detail, fenced to the selection, the Round number and the session. */
export function useRoundDetail({
  taskId,
  number,
  clientRef,
  revision = 0,
  active = true,
}: {
  readonly taskId: string | null;
  readonly number: number | null;
  readonly clientRef: RefObject<HubClient | null>;
  /** Changes when the Task or its derived Round stats change; re-reads the open Round. */
  readonly revision?: string | number;
  /** Preserve the last read while the workbench shows another tab. */
  readonly active?: boolean;
}): {
  readonly detail: RoundDetail | null;
  readonly loading: boolean;
  readonly error: string | null;
  readonly retry: () => void;
} {
  const [detail, setDetail] = useState<{client: HubClient; round: RoundDetail} | null>(null);
  const session = clientRef.current;
  const generation = roundGeneration(session, taskId);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const tokenRef = useRef(0);
  const abortRef = useRef<AbortController | null>(null);

  useEffect(() => {
    const client = clientRef.current;
    if (taskId === null || number === null || client === null) {
      setDetail(null);
      setLoading(false);
      setError(null);
      return;
    }
    if (!active) {
      setLoading(false);
      setError(null);
      return;
    }
    const token = ++tokenRef.current;
    abortRef.current?.abort();
    const controller = new AbortController();
    abortRef.current = controller;
    setLoading(true);
    setError(null);
    void readCachedTaskRound(client, taskId, number, controller.signal, revision)
      .then((read) => {
        if (tokenRef.current !== token || controller.signal.aborted) return;
        if (clientRef.current === client) setDetail({client, round: read});
      })
      .catch((loadError: unknown) => {
        if (tokenRef.current !== token || controller.signal.aborted || isAbortError(loadError)) return;
        setDetail(null);
        setError(loadError instanceof Error ? loadError.message : "The Round could not be loaded.");
      })
      .finally(() => {
        if (tokenRef.current === token) setLoading(false);
      });
    return () => controller.abort();
  }, [active, attempt, clientRef, session, number, revision, generation, taskId]);

  const retry = useCallback(() => setAttempt(value => value + 1), []);
  const current = detail?.client === session && detail.round.taskId === taskId && detail.round.number === number;
  return { detail: current ? detail.round : null, loading, error, retry };
}
