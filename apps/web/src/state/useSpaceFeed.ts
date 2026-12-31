import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { HubClient } from "../api/client";
import type { SpaceMessage } from "../api/types";
import { describeHubError } from "../api/errors";
import { HubApiError } from "../api/http";
import { sameJson } from "./sameJson";

const empty = { messages: [] as SpaceMessage[], cursor: null as string | null, error: "", unavailable: false, ready: false };

/** Whether the incoming newest page already matches the tail of the sorted history. */
function sameHead(prior: SpaceMessage[], rows: SpaceMessage[]): boolean {
  if (rows.length === 0 || rows.length > prior.length) return false;
  const tail = prior.slice(-rows.length);
  const byId = new Map(tail.map(message => [message.id, message]));
  return byId.size === tail.length && rows.every(message => {
    const existing = byId.get(message.id);
    return existing !== undefined && sameJson(existing, message);
  });
}

/** #404 publishes inbox.changed only for Inbox projections. Read one bounded Space head on a visible tab. */
export function useSpaceFeed(client: HubClient | null, space: string | undefined, connected: boolean, revision: number, open: boolean) {
  const [page, setPage] = useState({ ...empty, client, space });
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);
  const request = useRef<{ controller: AbortController; posted: boolean; refresh: boolean } | null>(null);
  const current = page.client === client && page.space === space ? page : empty;
  const [arrivals, setArrivals] = useState<SpaceMessage[]>([]);
  const seen = useRef<Set<string> | null>(null);
  // A receipt belongs to one visit, even across A → B → A or an access denial.
  const visit = useMemo(() => Symbol(), [client, space, current.unavailable]);
  const active = useRef<symbol | null>(visit);
  useLayoutEffect(() => {
    active.current = visit;
    return () => { active.current = null; };
  }, [visit]);
  const applyPage = useCallback((rows: SpaceMessage[], cursor?: string | null, older = false) => {
    if (active.current !== visit) return;
    const messages = rows.filter(m => m.spaceId === space && m.visibility === "space");
    if (!older && seen.current) {
      const fresh = messages.filter(m => !seen.current!.has(m.id));
      if (fresh.length) setArrivals(fresh);
    }
    if (!older) seen.current = new Set([...messages.map(m => m.id), ...Array.from(seen.current ?? []).slice(0, 50)]);
    setPage(prev => {
      const prior = prev.space === space && prev.client === client ? prev : empty;
      // Polling an unchanged head must not rebuild or re-sort the loaded history.
      if (!older && prior.ready && !prior.error && sameHead(prior.messages, messages)) return prev;
      // If the head advanced more than a page, restart at the new cursor rather than silently skipping a gap.
      const gap = !older && cursor !== undefined && !messages.some(m => prior.messages.some(p => p.id === m.id));
      const byId = new Map((gap ? [] : prior.messages).map(m => [m.id, m]));
      for (const m of messages) byId.set(m.id, m);
      const list = [...byId.values()].sort((a,b) => a.createdAtMs - b.createdAtMs || a.id.localeCompare(b.id));
      const nextCursor = older || gap || !prior.ready ? cursor ?? null : prior.cursor;
      // Polling an unchanged head must not invalidate every Dispatch consumer.
      if (prior.ready && !prior.error && prior.cursor === nextCursor && sameJson(prior.messages, list)) return prev;
      return { ...empty, client, space, ready: true, messages: list, cursor: nextCursor };
    });
  }, [client, space, visit]);
  const merge = useCallback((rows: SpaceMessage[]) => {
    if (active.current !== visit || current.unavailable) return;
    if (request.current) request.current.posted = true;
    applyPage(rows);
  }, [applyPage, visit, current.unavailable]);
  const changeBusy = useCallback((next: boolean) => {
    if (busyRef.current === next) return;
    busyRef.current = next;
    setBusy(next);
  }, []);
  const load = useCallback(async function load(before: string | null = null, silent = false): Promise<void> {
    if (!client?.listSpaceMessages || !space || request.current || !connected || active.current !== visit) return;
    const controller = new AbortController();
    const read = { controller, posted: false, refresh: false };
    request.current = read;
    // A background poll keeps the reader quiet unless the user is explicitly paging.
    if (!silent || before) changeBusy(true);
    try {
      // An empty or disjoint head sampled before a POST would erase its receipt.
      // Keep the confirmed rows and repeat that head, not a history continuation.
      while (true) {
        read.posted = false;
        read.refresh = false;
        const result = await client.listSpaceMessages(space, before, controller.signal, 30);
        if (controller.signal.aborted || active.current !== visit) return;
        if (!before && read.posted) continue;
        applyPage(result.messages, result.nextCursor, !!before);
        break;
      }
    } catch (err) {
      if (controller.signal.aborted || active.current !== visit) return;
      const unavailable = err instanceof HubApiError && [403, 404].includes(err.status);
      if (unavailable) {
        if (!current.unavailable) active.current = null;
        seen.current = null;
        setArrivals([]);
      }
      setPage(prev => ({ ...(unavailable || prev.space !== space || prev.client !== client ? empty : prev), client, space, unavailable,
        error: unavailable ? "Space Chat is unavailable for this Space or account." : describeHubError(err, "Could not load Space Chat.") }));
    } finally {
      if (request.current === read) {
        request.current = null;
        changeBusy(false);
        if (read.refresh) void load(null, true);
      }
    }
  }, [client, space, connected, applyPage, visit, current.unavailable, changeBusy]);
  useEffect(() => {
    seen.current = null;
    busyRef.current = false;
    setBusy(false);
    setArrivals([]);
    setPage({ ...empty, client, space });
  }, [client, space]);
  useEffect(() => {
    if (!connected || !space) return;
    // Steady head polls stay silent; explicit load/refresh and history paging announce busy.
    const poll = () => {
      if (!document.hidden && !current.unavailable) void load(null, true);
    };
    poll();
    const timer = window.setInterval(poll, open ? 5000 : 30000);
    document.addEventListener("visibilitychange", poll);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", poll);
    };
  }, [connected, space, open, current.unavailable, load]);
  // An Inbox revision asks for one extra head read without rebuilding the poll interval
  // or re-registering the visibility listener on every burst of messages.
  const seenRevision = useRef(revision);
  useEffect(() => {
    if (seenRevision.current === revision) return;
    seenRevision.current = revision;
    if (!connected || !space || document.hidden || current.unavailable) return;
    if (request.current) request.current.refresh = true;
    else void load(null, true);
  }, [revision, connected, space, current.unavailable, load]);
  useEffect(() => {
    if (!connected) {
      busyRef.current = false;
      setBusy(false);
    }
    return () => { request.current?.controller.abort(); request.current = null; };
  }, [load, connected]);
  // Keep the returned slice stable across unrelated renders so memoized readers
  // (Dispatch provider, drawer workbench) do not invalidate on every parent commit.
  return useMemo(
    () => ({ ...current, connected, load, busy, merge, arrivals }),
    [current, connected, load, busy, merge, arrivals],
  );
}
