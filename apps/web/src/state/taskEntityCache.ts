/**
 * Shared, session-scoped entity & in-flight request deduplication cache.
 *
 * Unifies overlapping reads across `cardFactReads`, `useObservations`,
 * `useRoundHistory` / `useRoundDetail`, and `useTaskDetail` so the same
 * `(client, taskId)` is never fetched twice concurrently or redundantly
 * within a short freshness window.
 */

import type { HubClient } from "../api/client";
import type { RoundDetail, TaskRecord } from "../api/types";

type GetTaskResponse = Awaited<ReturnType<HubClient["getTask"]>>;
type GetTaskRoundsResponse = Awaited<ReturnType<HubClient["getTaskRounds"]>>;

interface CacheEntry<T> {
  readonly value: T;
  readonly storedAtMs: number;
}

interface InFlightEntry<T = unknown> {
  readonly promise: Promise<T>;
  readonly controller: AbortController;
  refs: number;
}

interface SessionCache {
  readonly tasks: Map<string, CacheEntry<GetTaskResponse>>;
  readonly rounds: Map<string, CacheEntry<RoundDetail>>;
  readonly roundLists: Map<string, CacheEntry<GetTaskRoundsResponse>>;
  readonly inFlight: Map<string, InFlightEntry>;
  epoch: number;
}

const DEFAULT_TTL_MS = 2_000;
const sessions = new WeakMap<HubClient, SessionCache>();

function sessionFor(client: HubClient): SessionCache {
  let cache = sessions.get(client);
  if (!cache) {
    cache = {
      tasks: new Map(),
      rounds: new Map(),
      roundLists: new Map(),
      inFlight: new Map(),
      epoch: 0,
    };
    sessions.set(client, cache);
  }
  return cache;
}

function subscribeInFlight<T>(
  cache: SessionCache,
  key: string,
  entry: InFlightEntry<T>,
  signal?: AbortSignal,
): Promise<T> {
  if (signal?.aborted) {
    return Promise.reject(signal.reason ?? new DOMException("Aborted", "AbortError"));
  }
  entry.refs += 1;
  if (!signal) {
    return entry.promise;
  }
  return new Promise<T>((resolve, reject) => {
    let settled = false;
    const onAbort = () => {
      if (settled) return;
      settled = true;
      entry.refs -= 1;
      if (entry.refs <= 0) {
        if (cache.inFlight.get(key) === entry) cache.inFlight.delete(key);
        entry.controller.abort();
      }
      reject(signal.reason ?? new DOMException("Aborted", "AbortError"));
    };
    signal.addEventListener("abort", onAbort, { once: true });
    entry.promise.then(
      (value) => {
        if (settled) return;
        settled = true;
        signal.removeEventListener("abort", onAbort);
        resolve(value);
      },
      (err) => {
        if (settled) return;
        settled = true;
        signal.removeEventListener("abort", onAbort);
        reject(err);
      },
    );
  });
}

export function seedTaskCache(client: HubClient, record: TaskRecord): void {
  const cache = sessionFor(client);
  const existing = cache.tasks.get(record.id);
  if (existing && "task" in existing.value && existing.value.task.updatedAtMs >= record.updatedAtMs) {
    return;
  }
  cache.tasks.set(record.id, {
    value: { task: record } as GetTaskResponse,
    storedAtMs: Date.now(),
  });
}

export function invalidateTaskCache(client: HubClient | null, taskId: string | null = null): void {
  if (!client) return;
  const cache = sessions.get(client);
  if (!cache) return;
  cache.epoch += 1;
  if (taskId === null) {
    cache.tasks.clear();
    cache.rounds.clear();
    cache.roundLists.clear();
    cache.inFlight.clear();
    return;
  }
  cache.tasks.delete(taskId);
  cache.inFlight.delete(`task:${taskId}`);
  for (const key of cache.rounds.keys()) {
    if (key.startsWith(`${taskId}:`)) cache.rounds.delete(key);
  }
  for (const key of cache.roundLists.keys()) {
    if (key.startsWith(`${taskId}:`)) cache.roundLists.delete(key);
  }
  for (const key of cache.inFlight.keys()) {
    if (key.startsWith(`round:${taskId}:`) || key.startsWith(`rounds:${taskId}:`)) {
      cache.inFlight.delete(key);
    }
  }
}

export function readCachedTask(
  client: HubClient,
  taskId: string,
  signal?: AbortSignal,
  ttlMs = DEFAULT_TTL_MS,
): Promise<GetTaskResponse> {
  const cache = sessionFor(client);
  const hit = cache.tasks.get(taskId);
  if (hit && Date.now() - hit.storedAtMs <= ttlMs) {
    if (signal?.aborted) return Promise.reject(signal.reason ?? new DOMException("Aborted", "AbortError"));
    return Promise.resolve(hit.value);
  }
  const key = `task:${taskId}`;
  let entry = cache.inFlight.get(key) as InFlightEntry<GetTaskResponse> | undefined;
  if (!entry) {
    const startEpoch = cache.epoch;
    const controller = new AbortController();
    const promise = client
      .getTask(taskId, controller.signal)
      .then((res) => {
        if (cache.epoch === startEpoch) {
          cache.tasks.set(taskId, { value: res, storedAtMs: Date.now() });
        }
        return res;
      })
      .finally(() => {
        if (cache.inFlight.get(key)?.promise === promise) cache.inFlight.delete(key);
      });
    entry = { promise, controller, refs: 0 };
    cache.inFlight.set(key, entry);
  }
  return subscribeInFlight(cache, key, entry, signal);
}

export function readCachedTaskRound(
  client: HubClient,
  taskId: string,
  number: number,
  signal?: AbortSignal,
  ttlMs = DEFAULT_TTL_MS,
): Promise<RoundDetail> {
  const cache = sessionFor(client);
  const roundKey = `${taskId}:${number}`;
  const hit = cache.rounds.get(roundKey);
  if (hit && Date.now() - hit.storedAtMs <= ttlMs) {
    if (signal?.aborted) return Promise.reject(signal.reason ?? new DOMException("Aborted", "AbortError"));
    return Promise.resolve(hit.value);
  }
  const key = `round:${roundKey}`;
  let entry = cache.inFlight.get(key) as InFlightEntry<RoundDetail> | undefined;
  if (!entry) {
    const startEpoch = cache.epoch;
    const controller = new AbortController();
    const promise = client
      .getTaskRound(taskId, number, controller.signal)
      .then((res) => {
        if (cache.epoch === startEpoch) {
          cache.rounds.set(roundKey, { value: res, storedAtMs: Date.now() });
        }
        return res;
      })
      .finally(() => {
        if (cache.inFlight.get(key)?.promise === promise) cache.inFlight.delete(key);
      });
    entry = { promise, controller, refs: 0 };
    cache.inFlight.set(key, entry);
  }
  return subscribeInFlight(cache, key, entry, signal);
}

export function readCachedTaskRounds(
  client: HubClient,
  taskId: string,
  after: number | undefined,
  limit: number,
  signal?: AbortSignal,
  ttlMs = DEFAULT_TTL_MS,
): Promise<GetTaskRoundsResponse> {
  const cache = sessionFor(client);
  const listKey = `${taskId}:${after ?? "start"}:${limit}`;
  const hit = cache.roundLists.get(listKey);
  if (hit && Date.now() - hit.storedAtMs <= ttlMs) {
    if (signal?.aborted) return Promise.reject(signal.reason ?? new DOMException("Aborted", "AbortError"));
    return Promise.resolve(hit.value);
  }
  const key = `rounds:${listKey}`;
  let entry = cache.inFlight.get(key) as InFlightEntry<GetTaskRoundsResponse> | undefined;
  if (!entry) {
    const startEpoch = cache.epoch;
    const controller = new AbortController();
    const promise = client
      .getTaskRounds(taskId, after, limit, controller.signal)
      .then((res) => {
        if (cache.epoch === startEpoch) {
          cache.roundLists.set(listKey, { value: res, storedAtMs: Date.now() });
        }
        return res;
      })
      .finally(() => {
        if (cache.inFlight.get(key)?.promise === promise) cache.inFlight.delete(key);
      });
    entry = { promise, controller, refs: 0 };
    cache.inFlight.set(key, entry);
  }
  return subscribeInFlight(cache, key, entry, signal);
}
