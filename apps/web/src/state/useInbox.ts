import { useCallback, useEffect, useRef, useState } from "react";
import type { HubClient } from "../api/client";
import { HubApiError } from "../api/http";
import type { InboxMessage, InboxPage } from "../api/types";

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

/** The list already contains the full Markdown. Keep a single copy in memory
 * and refresh only the loaded range when the Hub invalidates it. */
export function useInbox(client: HubClient | null, revision: number, open: boolean, failSession: (client: HubClient) => void) {
  const [page, setPage] = useState<LoadedInbox | null>(null);
  const expanded = useRef(open);
  expanded.current = open;
  const latest = useRef<LoadedInbox | null>(null);
  const [error, setError] = useState<"refresh" | "more" | null>(null);
  const [loading, setLoading] = useState(false);
  const [marker, setMarker] = useState<Marker | null>(null);
  const write = useRef<AbortController | null>(null);
  const request = useRef<{ controller: AbortController; again: boolean } | null>(null);

  useEffect(() => {
    latest.current = null;
    setPage(null);
    setError(null);
    setLoading(false);
    setMarker(null);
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
      // A late response from before the denial must not restore message text.
      request.current?.controller.abort();
      write.current?.abort();
      request.current = null;
      write.current = null;
      latest.current = null;
      setPage(null);
      setMarker(null);
      setLoading(false);
      setError("refresh");
      return true;
    }
    return false;
  }, [client, failSession]);

  const load = useCallback(async (more = false, untilUnread = false) => {
    if (!client) return;
    if (request.current) {
      if (!more) request.current.again = true;
      return;
    }
    const read = { controller: new AbortController(), again: false };
    request.current = read;
    setLoading(true);
    do {
      read.again = false;
      const previous = latest.current;
      const prior = !more && expanded.current ? previous?.messages : undefined;
      const tail = prior?.at(-1)?.id;
      const messages = more && previous ? [...previous.messages] : [];
      let cursor = more ? previous?.nextCursor ?? null : null;
      try {
        // A new message can push the last visible row onto another page.
        // Use opaque cursors, including when a byte-limited page is short.
        let limit: number | undefined = more && untilUnread ? 50 : undefined;
        do {
          const next = await client.listInbox(cursor, read.controller.signal, limit);
          if (read.controller.signal.aborted) return;
          messages.push(...next.messages);
          const previousCursor = cursor;
          cursor = next.nextCursor;
          // An explicit Unread filter can follow a confirmed match across many
          // pages. Keep the normal list contiguous and avoid restarting the scan.
          if (more && untilUnread && expanded.current && cursor && cursor !== previousCursor &&
              next.messages.length && next.messages.every(message => message.readAtMs !== null)) continue;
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
        latest.current = { client, messages, nextCursor: cursor, version: Symbol() };
        setPage(latest.current);
        if (!write.current && !read.again) {
          // Retire failed writes once another operator changes the shared marker.
          setMarker(attempt => attempt?.error && messages.some(message =>
            message.id === attempt.id && (message.readAtMs === null) === attempt.read) ? attempt : null);
        }
        setError(null);
      } catch (cause) {
        if (read.controller.signal.aborted) return;
        if (rejected(cause)) return;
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

  async function toggleRead(message: InboxMessage) {
    if (!client || write.current || (marker && !marker.error)) return;
    const read = message.readAtMs === null;
    // getRandomValues is also available when a local Hub is served over HTTP.
    const key = marker?.id === message.id && marker.read === read
      ? marker.key : crypto.getRandomValues(new Uint32Array(4)).join("-");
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
        if (!controller.signal.aborted && latest.current) void load();
      }
    }
  }

  const visible = page?.client === client ? page : null;
  const unreadHere = visible?.messages.some(message => message.readAtMs === null) ?? false;
  const [olderUnread, setOlderUnread] = useState<{ client: HubClient; version?: symbol } | null>(null);
  // The Hub has no unread count. Probe only until the first unread message,
  // independently of the visible cursor. Never keep older Markdown or let
  // a background read block the reader, paging, or a shared marker write.
  useEffect(() => {
    if (!client || !visible?.nextCursor || unreadHere) {
      setOlderUnread(client && unreadHere ? { client } : null);
      return;
    }
    const controller = new AbortController();
    const { signal } = controller;
    async function check(source: LoadedInbox, cursor: string) {
      try {
        while (!signal.aborted) {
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
          if (!next.messages.length || next.nextCursor === cursor) return;
          cursor = next.nextCursor;
        }
      } catch (cause) {
        // Keep the last known marker on a transient read failure.
        if (!signal.aborted) rejected(cause);
      }
    }
    void check(visible, visible.nextCursor);
    return () => controller.abort();
  }, [client, visible, unreadHere, rejected]);
  const hasUnread = unreadHere || (!!visible?.nextCursor && olderUnread?.client === client);
  const olderMatch = !!visible && olderUnread?.version === visible.version;
  return { hasUnread, olderMatch, messages: visible?.messages ?? [], hasMore: visible?.nextCursor != null, loading, error, load, marker, toggleRead };
}
