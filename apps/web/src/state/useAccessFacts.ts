import { useEffect, useRef, useState } from "react";
import type { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type { WorkspaceHub } from "./workspaceHub";

type Session = Pick<WorkspaceHub, "clientRef" | "failSession">;
type Revision = { revision: string | number; attempt: number };

/** Each Space or queued Task owns one read. A newer hint requests one
 * trailing read. A different session or target cancels the whole chain. */
function useAccessFacts<T>(session: Session | undefined, id: string | null, revision: string | number,
  read: (client: HubClient, id: string, signal: AbortSignal) => Promise<T>) {
  const client = session?.clientRef.current;
  const failSession = session?.failSession;
  const [attempt, retry] = useState(0);
  const [result, setResult] = useState<(Revision & { client: HubClient; id: string; value: T | null }) | null>(null);
  const running = useRef<{ controller: AbortController; next?: Revision } | null>(null);
  useEffect(() => {
    setResult(null);
    return () => {
      running.current?.controller.abort();
      running.current = null;
    };
  }, [client, id]);

  useEffect(() => {
    if (!client || !id) return;
    if (running.current) {
      running.current.next = { revision, attempt };
      return;
    }
    const request = { controller: new AbortController(), next: undefined as Revision | undefined };
    running.current = request;
    const { signal } = request.controller;
    void (async () => {
      let target: Revision | undefined = { revision, attempt };
      while (target) {
        request.next = undefined;
        try {
          const value = await read(client, id, signal);
          if (signal.aborted) return;
          if (!request.next) setResult({ client, id, ...target, value });
        } catch (cause) {
          if (signal.aborted) return;
          if (cause instanceof HubApiError && cause.status === 401) {
            failSession?.(client);
            break;
          }
          if (!request.next) setResult({ client, id, ...target, value: null });
        }
        target = request.next;
      }
      running.current = null;
    })();
  }, [client, id, revision, attempt, read, failSession]);
  const current = result?.id === id && result.client === client && result.attempt === attempt ? result : null;
  const value = current?.revision === revision ? current.value : undefined;
  return { value, previous: current?.value, retry: () => retry(previous => previous + 1) };
}

const grants = (client: HubClient, spaceId: string, signal: AbortSignal) => client.listSpaceGrants(spaceId, signal);
const eligibility = (client: HubClient, taskId: string, signal: AbortSignal) => client.getTaskEligibility(taskId, signal);

export function useSpaceGrants(session: Session | undefined, spaceId: string | undefined, revision: number) {
  const { value, retry } = useAccessFacts(session, spaceId && spaceId !== "general" ? spaceId : null, revision, grants);
  return { value, retry };
}

export function useEligibility(hub: WorkspaceHub, taskId: string, updatedAtMs: number) {
  return useAccessFacts(hub, taskId, `${updatedAtMs}/${hub.spaceRevision}/${hub.workerRevision}`, eligibility);
}
