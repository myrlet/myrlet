/**
 * Fetch-based SSE reader for Hub invalidation hints.
 *
 * Why `fetch` and not `EventSource`: the Hub authenticates the Admin SSE stream with
 * the same-origin HttpOnly `myrlet_admin` browser-session cookie, and a `fetch` reader
 * lets this module carry credentials, resume with `Last-Event-ID`, and surface typed
 * failures. This module owns frame parsing and the stream loop; the HTTP client owns
 * reads, writes, and session construction.
 */

import type { HubEventEnvelope } from "./types";
import {
  HubApiError,
  buildUrl,
  credentialedRequest,
  errorFromBody,
  isAbortError,
  parseJson,
} from "./http";

/** Terminal reason an event stream stopped; the caller decides how to retry. */
export type EventStreamOutcome =
  | "aborted"
  | "unauthorized"
  | "cursor_expired"
  | "disconnected"
  | "ended";

export interface EventStreamHandlers {
  /** The stream is open and authenticated. */
  onOpen?: () => void;
  /** One parsed invalidation hint. */
  onEvent: (event: HubEventEnvelope) => void;
  /** The token was rejected; the stream is gone. */
  onUnauthorized?: (error: HubApiError) => void;
  /** The resume cursor fell outside retention; reload the Snapshot. */
  onCursorExpired?: (error: HubApiError) => void;
  /** A transient network/stream failure; retry with backoff. */
  onDisconnect?: (error?: unknown) => void;
}

export interface EventStreamOptions {
  readonly baseUrl: string;
  readonly cursor: number | null | undefined;
  readonly signal: AbortSignal;
  readonly handlers: EventStreamHandlers;
}

/**
 * Parse one SSE frame into a `HubEventEnvelope`.
 *
 * Frames carry `id:` (the event sequence) and `data:` (the JSON envelope).
 * Comment lines (`:`) and unknown fields (`event:`, `retry:`) are ignored.
 */
export function parseEventFrame(frame: string): HubEventEnvelope | null {
  let frameId: number | null = null;
  const dataLines: string[] = [];

  for (const rawLine of frame.split("\n")) {
    const line = rawLine.endsWith("\r") ? rawLine.slice(0, -1) : rawLine;
    if (line === "" || line.startsWith(":")) {
      continue;
    }
    const colon = line.indexOf(":");
    const field = colon === -1 ? line : line.slice(0, colon);
    let value = colon === -1 ? "" : line.slice(colon + 1);
    if (value.startsWith(" ")) {
      value = value.slice(1);
    }
    if (field === "data") {
      dataLines.push(value);
    } else if (field === "id") {
      const parsed = Number.parseInt(value, 10);
      if (Number.isFinite(parsed)) {
        frameId = parsed;
      }
    }
  }

  if (dataLines.length === 0) {
    return null;
  }

  const parsed = parseJson(dataLines.join("\n"));
  if (typeof parsed !== "object" || parsed === null) {
    return null;
  }

  const envelope = parsed as HubEventEnvelope;
  if (typeof envelope.seq !== "number") {
    if (frameId === null) {
      return null;
    }
    envelope.seq = frameId;
  }
  return envelope;
}

async function readStreamError(response: Response): Promise<HubApiError> {
  let text = "";
  try {
    text = await response.text();
  } catch {
    text = "";
  }
  return errorFromBody(response.status, parseJson(text));
}

/**
 * Stream Hub invalidation hints until the connection ends or `signal` aborts.
 *
 * Resolves with the terminal outcome after invoking the matching handler; it
 * never throws for expected stream states. `cursor` is sent as `Last-Event-ID`
 * so Hub can backfill (and answer `410 CursorExpired`).
 */
export async function openEventStream({
  baseUrl,
  cursor,
  signal,
  handlers,
}: EventStreamOptions): Promise<EventStreamOutcome> {
  const headers: Record<string, string> = {
    Accept: "text/event-stream",
    "Cache-Control": "no-cache",
  };
  if (typeof cursor === "number" && Number.isFinite(cursor) && cursor > 0) {
    headers["Last-Event-ID"] = String(cursor);
  }

  let response: Response;
  try {
    response = await fetch(buildUrl(baseUrl, "/v1/events"), {
      method: "GET",
      headers,
      signal,
      cache: "no-store",
      ...credentialedRequest(),
    });
  } catch (error) {
    if (signal.aborted || isAbortError(error)) {
      return "aborted";
    }
    handlers.onDisconnect?.(error);
    return "disconnected";
  }

  if (!response.ok) {
    const error = await readStreamError(response);
    if (response.status === 401) {
      handlers.onUnauthorized?.(error);
      return "unauthorized";
    }
    if (response.status === 410) {
      handlers.onCursorExpired?.(error);
      return "cursor_expired";
    }
    handlers.onDisconnect?.(error);
    return "disconnected";
  }

  const body = response.body;
  if (!body) {
    handlers.onDisconnect?.(
      new HubApiError(
        response.status,
        "StreamUnavailable",
        "The Hub returned an event stream without a body.",
      ),
    );
    return "disconnected";
  }

  handlers.onOpen?.();

  const reader = body.getReader();
  const decoder = new TextDecoder();
  let buffer = "";

  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) {
        break;
      }
      buffer += decoder.decode(value, { stream: true });
      buffer = buffer.replace(/\r\n/g, "\n");

      let boundary = buffer.indexOf("\n\n");
      while (boundary !== -1) {
        const frame = buffer.slice(0, boundary);
        buffer = buffer.slice(boundary + 2);
        const event = parseEventFrame(frame);
        if (event) {
          handlers.onEvent(event);
        }
        boundary = buffer.indexOf("\n\n");
      }
    }

    buffer += decoder.decode();
    if (buffer.trim() !== "") {
      const event = parseEventFrame(buffer);
      if (event) {
        handlers.onEvent(event);
      }
    }
    return signal.aborted ? "aborted" : "ended";
  } catch (error) {
    if (signal.aborted || isAbortError(error)) {
      return "aborted";
    }
    handlers.onDisconnect?.(error);
    return "disconnected";
  } finally {
    try {
      reader.releaseLock();
    } catch {
      // The reader was already released; nothing to do.
    }
    try {
      await body.cancel();
    } catch {
      // The stream is already closed or errored.
    }
  }
}
