import { useCallback, useEffect, useRef, useState } from "react";
import type { HubClient } from "../api/client";
import { describeHubError } from "../api/errors";
import { HubApiError } from "../api/http";
import type { AnswerInboxRequest, InboxMessage, InboxPage, InboxTaskSummary } from "../api/types";

interface LoadedInbox extends InboxPage {
  client: HubClient;
  version: symbol;
}

interface Marker {
  id: string;
  read: boolean;
  key: string;
  error?: string;
}

interface DecisionAction {
  id: string;
  kind: "answer" | "withdraw";
  payloadKey: string;
  key: string;
  error?: string;
}

function randomIdempotencyKey(): string {
  return crypto.getRandomValues(new Uint32Array(4)).join("-");
}

/** The list already contains the full Markdown. Keep a single copy in memory
 * and refresh only the loaded range when the Hub invalidates it. */
export function useInbox(client: HubClient | null, revision: number, open: boolean, failSession: (client: HubClient) => void, focusMessageId?: string) {
  const [page, setPage] = useState<LoadedInbox | null>(null);
  const expanded = useRef(open);
  expanded.current = open;
  const latest = useRef<LoadedInbox | null>(null);
  const [error, setError] = useState<"refresh" | "more" | null>(null);
  const [loading, setLoading] = useState(false);
  const [marker, setMarker] = useState<Marker | null>(null);
  const [decisionAction, setDecisionAction] = useState<DecisionAction | null>(null);
  const [summaryByTask, setSummaryByTask] = useState<ReadonlyMap<string, InboxTaskSummary>>(() => new Map());
  const [pinned, pin] = useState<InboxMessage>();
  const [mutationRevision, setMutationRevision] = useState(0);
  const write = useRef<AbortController | null>(null);
  const summaryRequest = useRef<AbortController | null>(null);
  const request = useRef<{ controller: AbortController; again: boolean } | null>(null);

  function commitDecision(updated: InboxMessage, controller: AbortController) {
    if (controller.signal.aborted || !latest.current) return false;
    latest.current = {
      ...latest.current,
      messages: latest.current.messages.map(item => item.id === updated.id ? updated : item),
      version: Symbol(),
    };
    setPage(latest.current);
    pin(current => current?.id === updated.id ? updated : current);
    setDecisionAction(null);
    return true;
  }

  useEffect(() => {
    latest.current = null;
    setPage(null);
    pin(undefined);
    setError(null);
    setLoading(false);
    setMarker(null);
    setDecisionAction(null);
    setSummaryByTask(new Map());
    return () => {
      request.current?.controller.abort();
      write.current?.abort();
      request.current = null;
      write.current = null;
    };
  }, [client]);

  const rejected = useCallback((cause: unknown) => {
    if (!client || !(cause instanceof HubApiError)) return false;
    if (cause.status === 401) {
      failSession(client);
      return true;
    }
    if (cause.status === 403) {
      // A late response from before the denial must not restore message text or counts.
      summaryRequest.current?.abort();
      request.current?.controller.abort();
      write.current?.abort();
      request.current = null;
      write.current = null;
      latest.current = null;
      setPage(null);
      pin(undefined);
      setMarker(null);
      setDecisionAction(null);
      setSummaryByTask(new Map());
      setLoading(false);
      setError("refresh");
      return true;
    }
    return false;
  }, [client, failSession]);

  const load = useCallback(async (more = false, untilUnread = false) => {
    if (!client || (more && latest.current?.nextCursor == null)) return;
    if (request.current) {
      if (!more) request.current.again = true;
      return;
    }
    const read = { controller: new AbortController(), again: false };
    request.current = read;
    setLoading(true);
    do {
      // A retried continuation still owes any queued refresh of the head.
      if (!more) read.again = false;
      const previous = latest.current;
      const prior = !more && expanded.current ? previous?.messages : undefined;
      const tail = prior?.at(-1)?.id;
      const messages = more && previous ? [...previous.messages] : [];
      let cursor = more ? previous?.nextCursor ?? null : null;
      try {
        // A new message can push the last visible row onto another page.
        // Use opaque cursors, including when a byte-limited page is short.
        const cursors = new Set<string>();
        let limit: number | undefined = more && untilUnread ? 50 : undefined;
        do {
          const next = await client.listInbox(cursor, read.controller.signal, limit);
          if (read.controller.signal.aborted) return;
          if (cursor !== null) cursors.add(cursor);
          cursor = next.nextCursor;
          if (cursor !== null && (!next.messages.length || cursors.has(cursor))) {
            throw new Error("Inbox cursor did not advance");
          }
          messages.push(...next.messages);
          // An explicit Unread filter can follow a confirmed match across many
          // pages. Keep the normal list contiguous and avoid restarting the scan.
          if (more && untilUnread && expanded.current && cursor &&
              next.messages.every(message => message.readAtMs !== null)) continue;
          // A change in page boundaries can move the old tail into the middle of a page.
          // Retain the full page so its continuation never skips a message.
          if (!prior || !tail || !next.messages.length || !expanded.current ||
              next.messages.some(message => message.id === tail)) break;
          const last = next.messages.at(-1)!.id;
          const position = prior.findIndex(message => message.id === last);
          // Request exactly the rows displaced by insertions. Reading another
          // full page for every new message would eventually load the archive.
          limit = position < 0 ? undefined : Math.min(50, prior.length - position - 1);
        } while (cursor !== null);
        // A decision receipt committed during this read. Retry from the updated
        // page rather than briefly restoring the old form (including on Load more).
        if (previous !== latest.current) {
          read.again = true;
          continue;
        }
        latest.current = { client, messages, nextCursor: cursor, version: Symbol() };
        setPage(latest.current);
        if (!write.current && !read.again) {
          // Absence from the page proves nothing about a pinned message.
          setMarker(attempt => attempt?.error && !messages.some(message =>
            message.id === attempt.id && (message.readAtMs !== null) === attempt.read) ? attempt : null);
        }
        setError(null);
      } catch (cause) {
        if (read.controller.signal.aborted) return;
        if (rejected(cause)) return;
        // Do not leave the entire Inbox busy if the post-write read failed.
        if (!write.current && !read.again) setMarker(attempt => attempt?.error ? attempt : null);
        setError(more && latest.current ? "more" : "refresh");
      }
      more = false;
    } while (read.again);
    request.current = null;
    setLoading(false);
  }, [client, rejected]);

  useEffect(() => {
    // The write's trailing read also covers invalidations received in flight.
    if (!write.current) void load();
  }, [load, revision]);

  const pendingWrite = (marker && !marker.error) || (decisionAction && !decisionAction.error);
  async function toggleRead(message: InboxMessage) {
    if (!client || write.current || pendingWrite) return;
    const read = message.readAtMs === null;
    // getRandomValues is also available when a local Hub is served over HTTP.
    const key = marker?.id === message.id && marker.read === read
      ? marker.key : randomIdempotencyKey();
    const controller = new AbortController();
    write.current = controller;
    const attempt = { id: message.id, read, key };
    setMarker(attempt);
    try {
      await client.setInboxRead(message.id, read, key, controller.signal);
    } catch (cause) {
      if (controller.signal.aborted || rejected(cause)) return;
      setMarker({ ...attempt, error: "Could not update the shared read status." });
    } finally {
      if (write.current === controller) {
        write.current = null;
        // A replayed receipt may predate another operator’s read marker.
        if (!controller.signal.aborted && latest.current) {
          setMutationRevision(v => v + 1);
          void load();
        }
      }
    }
  }

  async function answerMessage(message: InboxMessage, payload: AnswerInboxRequest): Promise<boolean> {
    if (!client || write.current || pendingWrite) return false;
    const payloadKey = payload.choiceId != null ? `choice:${payload.choiceId}` : `text:${payload.text ?? ""}`;
    const key =
      decisionAction?.id === message.id &&
      decisionAction.kind === "answer" &&
      decisionAction.payloadKey === payloadKey
        ? decisionAction.key
        : randomIdempotencyKey();
    const controller = new AbortController();
    write.current = controller;
    const attempt: DecisionAction = { id: message.id, kind: "answer", payloadKey, key };
    setDecisionAction(attempt);
    try {
      const updated = await client.answerInboxMessage(message.id, payload, key, controller.signal);
      return commitDecision(updated, controller);
    } catch (cause) {
      if (controller.signal.aborted || rejected(cause)) return false;
      setDecisionAction({
        ...attempt,
        error: describeHubError(cause, "Could not submit the decision answer."),
      });
      return false;
    } finally {
      if (write.current === controller) {
        write.current = null;
        if (!controller.signal.aborted && latest.current) {
          setMutationRevision(v => v + 1);
          void load();
        }
      }
    }
  }

  async function withdrawMessage(message: InboxMessage): Promise<boolean> {
    if (!client || write.current || pendingWrite) return false;
    const key =
      decisionAction?.id === message.id && decisionAction.kind === "withdraw"
        ? decisionAction.key
        : randomIdempotencyKey();
    const controller = new AbortController();
    write.current = controller;
    const attempt: DecisionAction = { id: message.id, kind: "withdraw", payloadKey: "withdraw", key };
    setDecisionAction(attempt);
    try {
      const updated = await client.withdrawInboxMessage(message.id, key, controller.signal);
      return commitDecision(updated, controller);
    } catch (cause) {
      if (controller.signal.aborted || rejected(cause)) return false;
      setDecisionAction({
        ...attempt,
        error: describeHubError(cause, "Could not withdraw the decision request."),
      });
      return false;
    } finally {
      if (write.current === controller) {
        write.current = null;
        if (!controller.signal.aborted && latest.current) {
          setMutationRevision(v => v + 1);
          void load();
        }
      }
    }
  }

  const visible = page?.client === client ? page : null;
  const hasVisible = visible !== null;
  // A Chat decision may precede the loaded Inbox page. Read that exact id without walking the archive.
  const missing = focusMessageId && !visible?.messages.some(m => m.id === focusMessageId) ? focusMessageId : null;
  useEffect(() => {
    if (!client || !missing || !hasVisible) {
      pin(undefined);
      return;
    }
    // Keep the current row (including an unsent draft) mounted during refresh.
    pin(current => current?.id === missing ? current : undefined);
    const controller = new AbortController();
    client.getInboxMessage(missing, controller.signal).then(message => {
      if (controller.signal.aborted || message.id !== missing) return;
      setMarker(attempt => attempt?.error && attempt.id === missing &&
        (message.readAtMs !== null) === attempt.read ? null : attempt);
      // Decisions resolve once. A stale point read cannot undo a confirmed receipt.
      pin(current => current?.id === missing && (current.answer || current.withdrawnAtMs != null)
        && !message.answer && message.withdrawnAtMs == null ? current : message);
    }).catch(err => {
      if (!controller.signal.aborted && !rejected(err)) setError("refresh");
    });
    return () => controller.abort();
  }, [client, missing, hasVisible, rejected, revision, mutationRevision]);
  const messages = visible && missing && pinned?.id === missing ? [pinned, ...visible.messages] : visible?.messages ?? [];
  const unreadHere = messages.some(message => message.readAtMs === null);
  const [olderUnread, setOlderUnread] = useState<{ client: HubClient; version?: symbol } | null>(null);
  const [summaryStatus, setSummaryStatus] = useState<"unknown" | "available" | "unavailable">("unknown");

  // Prefer the bounded `/v1/inbox/summary` endpoint over scanning full history.
  useEffect(() => {
    if (!client || typeof client.getInboxSummary !== "function") {
      setSummaryStatus("unavailable");
      return;
    }
    const controller = new AbortController();
    const { signal } = controller;
    summaryRequest.current = controller;
    async function loadSummary(activeClient: HubClient) {
      const map = new Map<string, InboxTaskSummary>();
      let cursor: string | null = null;
      try {
        const cursors = new Set<string>();
        while (!signal.aborted) {
          const next = await activeClient.getInboxSummary(cursor, signal, 100);
          if (signal.aborted) return;
          for (const entry of next.tasks) {
            map.set(entry.taskId, entry);
          }
          if (!next.nextCursor) break;
          if (!next.tasks.length || cursors.has(next.nextCursor)) throw new Error("Summary cursor did not advance");
          cursor = next.nextCursor;
          cursors.add(cursor);
        }
        if (!signal.aborted) {
          setSummaryByTask(map);
          setSummaryStatus("available");
        }
      } catch (cause) {
        if (!signal.aborted) {
          rejected(cause);
          setSummaryStatus("unavailable");
        }
      }
    }
    void loadSummary(client);
    return () => controller.abort();
  }, [client, revision, mutationRevision, rejected]);

  // Fallback probe only when `/v1/inbox/summary` is confirmed unavailable (e.g. older mocks).
  useEffect(() => {
    if (summaryStatus !== "unavailable" || !client || !visible?.nextCursor || unreadHere) {
      setOlderUnread(client && unreadHere ? { client } : null);
      return;
    }
    const controller = new AbortController();
    const { signal } = controller;
    async function check(source: LoadedInbox, cursor: string) {
      try {
        const cursors = new Set<string>();
        while (!signal.aborted) {
          cursors.add(cursor);
          const next = await source.client.listInbox(cursor, signal, 50);
          if (signal.aborted) return;
          if (next.messages.some(message => message.readAtMs === null)) {
            setOlderUnread({ client: source.client, version: source.version });
            return;
          }
          if (!next.nextCursor) {
            setOlderUnread(null);
            return;
          }
          if (!next.messages.length || cursors.has(next.nextCursor)) return;
          cursor = next.nextCursor;
        }
      } catch (cause) {
        // Keep the last known marker on a transient read failure.
        if (!signal.aborted) rejected(cause);
      }
    }
    void check(visible, visible.nextCursor);
    return () => controller.abort();
  }, [summaryStatus, client, visible, unreadHere, rejected]);

  const summaryAvailable = summaryStatus === "available";
  const summaryHasPending = Array.from(summaryByTask.values()).some((entry) => entry.pendingDecisionCount > 0);
  // Pending is independent of the shared marker. Only notices have summary
  // read counts; use actual readAtMs for all loaded decisions, including pins.
  const summaryHasUnread = Array.from(summaryByTask.values()).some(entry => entry.unreadNoticeCount > 0);
  const hasPendingDecisions =
    summaryHasPending ||
    messages.some(m => m.decision && !m.answer && m.withdrawnAtMs == null);
  const hasUnread = summaryAvailable
    ? unreadHere || (visible?.nextCursor !== null && summaryHasUnread)
    : unreadHere || (!!visible?.nextCursor && olderUnread?.client === client);
  const olderMatch = summaryAvailable
    ? !unreadHere && !!visible?.nextCursor && summaryHasUnread
    : !!visible && olderUnread?.version === visible.version;
  return {
    hasUnread,
    hasPendingDecisions,
    summaryByTask,
    olderMatch,
    messages,
    hasMore: visible?.nextCursor != null,
    loading,
    error,
    load,
    marker,
    toggleRead,
    decisionAction,
    answerMessage,
    withdrawMessage,
  };
}
