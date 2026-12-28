/** Only Round detail is shared between cards and the workbench. Card records
 * and observation pages already have a single, version-aware owner. */
import type { HubClient } from "../api/client";
import type { RoundDetail } from "../api/types";

interface Read {
  revision: string | number;
  promise: Promise<RoundDetail>;
  controller: AbortController;
  refs: number;
  completedAt?: number;
}

interface TaskRounds {
  generation: number;
  activity: number;
  reads: Map<number, Read>;
}

const sessions = new WeakMap<HubClient, { generation: number; tasks: Map<string, TaskRounds> }>();
let nextGeneration = 0;
const TTL_MS = 2_000;

function roundsFor(client: HubClient, taskId: string) {
  let session = sessions.get(client);
  if (!session) {
    session = { generation: 0, tasks: new Map() };
    sessions.set(client, session);
  }
  let task = session.tasks.get(taskId);
  if (!task) {
    task = { generation: session.generation, activity: 0, reads: new Map() };
    session.tasks.set(taskId, task);
  }
  return task;
}

/** Round result corrections need not advance the parent Task's updatedAtMs.
 * Readers sample this generation when the Hub publishes the next Snapshot. */
export function roundGeneration(client: HubClient | null, taskId: string | null) {
  const session = client && sessions.get(client);
  return session && taskId ? session.tasks.get(taskId)?.generation ?? session.generation : 0;
}

/** A tool can complete in place without advancing activityCount or updatedAtMs. */
export function invalidateActivity(client: HubClient, taskId: string) {
  roundsFor(client, taskId).activity++;
}

export function activityGeneration(client: HubClient, taskId: string) {
  return sessions.get(client)?.tasks.get(taskId)?.activity ?? 0;
}

export function invalidateTaskCache(client: HubClient | null, taskId: string | null = null) {
  if (!client) return;
  if (taskId === null) {
    sessions.set(client, { generation: ++nextGeneration, tasks: new Map() });
    return;
  }
  const task = roundsFor(client, taskId);
  task.generation = ++nextGeneration;
  // Existing subscribers own cancellation. Detached replies cannot populate a replacement entry.
  task.reads.clear();
}

export function readCachedTaskRound(
  client: HubClient,
  taskId: string,
  number: number,
  signal: AbortSignal,
  revision: string | number,
): Promise<RoundDetail> {
  if (signal.aborted) return Promise.reject(signal.reason);
  const { reads } = roundsFor(client, taskId);
  let read = reads.get(number);
  if (!read || read.revision !== revision || (read.completedAt !== undefined && Date.now() - read.completedAt > TTL_MS)) {
    const controller = new AbortController();
    const promise = client.getTaskRound(taskId, number, controller.signal);
    const entry: Read = { revision, promise, controller, refs: 0 };
    reads.set(number, entry);
    promise.then(
      () => { entry.completedAt = Date.now(); },
      () => { if (reads.get(number) === entry) reads.delete(number); },
    );
    read = entry;
  }
  const entry = read;
  if (entry.completedAt !== undefined) return entry.promise;
  entry.refs++;
  return new Promise((resolve, reject) => {
    const abort = () => {
      if (--entry.refs === 0) {
        if (reads.get(number) === entry) reads.delete(number);
        entry.controller.abort();
      }
      reject(signal.reason);
    };
    signal.addEventListener("abort", abort, { once: true });
    entry.promise.then(resolve, reject).finally(() => signal.removeEventListener("abort", abort));
  });
}
