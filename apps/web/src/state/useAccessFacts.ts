import { useEffect, useState } from "react";
import type { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type { WorkspaceHub } from "./workspaceHub";

type Session = Pick<WorkspaceHub, "clientRef" | "failSession">;

/** The active Space or queued Task owns one read. Fence the result by both
 * identity and revision so an obsolete grant is never shown as current. */
function useAccessFacts<T>(session: Session | undefined, id: string | null, revision: string | number,
  read: (client: HubClient, id: string, signal: AbortSignal) => Promise<T>) {
  const client = session?.clientRef.current;
  const failSession = session?.failSession;
  const [attempt, retry] = useState(0);
  const [result, setResult] = useState<{
    client: HubClient; id: string; revision: string | number; attempt: number; value: T | null;
  } | null>(null);
  useEffect(() => {
    if (!client || !id) return;
    const controller = new AbortController();
    const target = { client, id, revision, attempt };
    void read(client, id, controller.signal).then(value => {
      if (!controller.signal.aborted) setResult({ ...target, value });
    }).catch(cause => {
      if (controller.signal.aborted) return;
      if (cause instanceof HubApiError && cause.status === 401) failSession?.(client);
      else setResult({ ...target, value: null });
    });
    return () => controller.abort();
  }, [client, id, revision, attempt, read, failSession]);
  const current = result && result.id === id && result.client === client && result.attempt === attempt;
  const value = current && result.revision === revision ? result.value : undefined;
  return { value, retry: () => retry(previous => previous + 1) };
}

const grants = (client: HubClient, spaceId: string, signal: AbortSignal) => client.listSpaceGrants(spaceId, signal);
const eligibility = (client: HubClient, taskId: string, signal: AbortSignal) => client.getTaskEligibility(taskId, signal);

export function useSpaceGrants(session: Session | undefined, spaceId: string | undefined, revision: number) {
  return useAccessFacts(session, spaceId && spaceId !== "general" ? spaceId : null, revision, grants);
}

export function useEligibility(hub: WorkspaceHub, taskId: string, updatedAtMs: number) {
  return useAccessFacts(hub, taskId, `${updatedAtMs}/${hub.spaceRevision}/${hub.workerRevision}`, eligibility);
}
